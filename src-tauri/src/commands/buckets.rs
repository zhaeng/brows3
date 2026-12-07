use crate::commands::profiles::ProfileState;
use crate::commands::users::admin_get;
use crate::credentials::{CredentialType, Profile};
use crate::error::{AppError, Result as AppResult};
use crate::s3::{self, BucketInfo, S3State};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tauri::State;

#[derive(Debug, Serialize, Deserialize)]
pub struct BucketWithRegion {
    pub name: String,
    pub owner: Option<String>,
    pub region: String,
    pub creation_date: Option<String>,
    pub object_count: Option<u64>,
    pub total_size: Option<u64>,
    pub total_size_formatted: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AdminBucketUsage {
    #[serde(default)]
    size: u64,
    #[serde(default)]
    num_objects: u64,
}

#[derive(Debug, Deserialize)]
struct AdminBucket {
    bucket: String,
    owner: String,
    #[serde(default)]
    creation_time: Option<String>,
    #[serde(default)]
    usage: HashMap<String, AdminBucketUsage>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AdminBucketResponse {
    List(Vec<AdminBucket>),
    Page {
        buckets: Vec<AdminBucket>,
        #[serde(default)]
        truncated: bool,
        #[serde(default)]
        marker: Option<String>,
    },
}

fn admin_bucket_info(bucket: AdminBucket, region: &str) -> BucketWithRegion {
    let (total_size, object_count) =
        bucket
            .usage
            .values()
            .fold((0_u64, 0_u64), |(size, count), usage| {
                (
                    size.saturating_add(usage.size),
                    count.saturating_add(usage.num_objects),
                )
            });
    BucketWithRegion {
        name: bucket.bucket,
        owner: Some(bucket.owner),
        region: region.to_string(),
        creation_date: bucket.creation_time,
        object_count: Some(object_count),
        total_size: Some(total_size),
        total_size_formatted: Some(s3::format_size(total_size)),
    }
}

async fn list_admin_buckets(profile: &Profile, region: &str) -> AppResult<Vec<BucketWithRegion>> {
    let mut buckets = Vec::new();
    let mut marker: Option<String> = None;
    let mut seen_markers = HashSet::new();
    loop {
        let mut parameters = vec![("stats", "true"), ("max-entries", "1000")];
        if let Some(value) = marker.as_deref() {
            parameters.push(("marker", value));
        }
        let body = admin_get(profile, "bucket", &parameters).await?;
        let response: AdminBucketResponse = serde_json::from_slice(&body).map_err(|error| {
            AppError::RgwAdminError(format!("Could not decode the bucket list: {error}"))
        })?;
        match response {
            AdminBucketResponse::List(items) => {
                buckets.extend(
                    items
                        .into_iter()
                        .map(|bucket| admin_bucket_info(bucket, region)),
                );
                break;
            }
            AdminBucketResponse::Page {
                buckets: items,
                truncated,
                marker: next_marker,
            } => {
                buckets.extend(
                    items
                        .into_iter()
                        .map(|bucket| admin_bucket_info(bucket, region)),
                );
                if !truncated {
                    break;
                }
                let next_marker = next_marker.ok_or_else(|| {
                    AppError::RgwAdminError(
                        "Admin Ops marked the bucket list as truncated but returned no marker."
                            .into(),
                    )
                })?;
                if !seen_markers.insert(next_marker.clone()) {
                    return Err(AppError::RgwAdminError(
                        "Admin Ops repeated the bucket pagination marker.".into(),
                    ));
                }
                marker = Some(next_marker);
            }
        }
    }
    buckets.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    buckets.dedup_by(|left, right| left.name == right.name);
    Ok(buckets)
}

/// List all accessible S3 buckets
#[tauri::command]
pub async fn list_buckets(
    profile_state: State<'_, ProfileState>,
    s3_state: State<'_, S3State>,
) -> Result<Vec<BucketInfo>, String> {
    // Get active profile
    let profile_manager = profile_state.read().await;
    let active_profile = profile_manager
        .get_active_profile()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "No active profile selected".to_string())?;

    drop(profile_manager);

    // Get S3 client
    let mut s3_manager = s3_state.write().await;
    let client = s3_manager
        .get_client(&active_profile)
        .await
        .map_err(|e| e.to_string())?
        .clone();
    drop(s3_manager);

    // List buckets
    let buckets = s3::client::list_buckets(&client)
        .await
        .map_err(|e| e.to_string())?;

    Ok(buckets)
}

/// List buckets with their regions
#[tauri::command]
pub async fn list_buckets_with_regions(
    expected_profile_id: String,
    profile_state: State<'_, ProfileState>,
    s3_state: State<'_, S3State>,
) -> Result<Vec<BucketWithRegion>, String> {
    // Get active profile
    let profile_manager = profile_state.read().await;
    let active_profile = profile_manager
        .get_active_profile()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "No active profile selected".to_string())?;

    if active_profile.id != expected_profile_id {
        return Err("The active profile changed. Refresh the bucket list.".into());
    }

    drop(profile_manager);

    let is_custom_endpoint = matches!(
        &active_profile.credential_type,
        CredentialType::CustomEndpoint { .. }
    );
    let profile_region = active_profile
        .region
        .clone()
        .unwrap_or_else(|| "us-east-1".to_string());

    if is_custom_endpoint {
        match list_admin_buckets(&active_profile, &profile_region).await {
            Ok(buckets) => {
                s3_state.write().await.set_bucket_regions(
                    &active_profile,
                    buckets.iter().map(|bucket| bucket.name.as_str()),
                    &profile_region,
                );
                return Ok(buckets);
            }
            Err(error) => {
                log::warn!(
                    "Ceph Admin Ops bucket discovery failed; falling back to S3 ListBuckets: {error}"
                );
            }
        }
    }

    // Get S3 client
    let mut s3_manager = s3_state.write().await;
    let client = s3_manager
        .get_client(&active_profile)
        .await
        .map_err(|e| e.to_string())?
        .clone();
    drop(s3_manager);

    // List buckets
    let buckets = s3::client::list_buckets(&client)
        .await
        .map_err(|e| e.to_string())?;

    // For custom endpoints (non-AWS providers like Linode, DigitalOcean, MinIO, etc.),
    // the GetBucketLocation API is often unsupported and causes "dispatch failure" errors.
    // Use the profile's configured region directly instead of querying per-bucket.
    if is_custom_endpoint {
        // Skip GetBucketLocation entirely for custom endpoints
        s3_state.write().await.set_bucket_regions(
            &active_profile,
            buckets.iter().map(|bucket| bucket.name.as_str()),
            &profile_region,
        );
        let buckets_with_regions: Vec<BucketWithRegion> = buckets
            .into_iter()
            .map(|bucket| BucketWithRegion {
                name: bucket.name,
                owner: bucket.owner,
                region: profile_region.clone(),
                creation_date: bucket.creation_date,
                object_count: bucket.object_count,
                total_size: bucket.total_size,
                total_size_formatted: bucket.total_size_formatted,
            })
            .collect();

        return Ok(buckets_with_regions);
    }

    // For standard AWS profiles, fetch regions in PARALLEL for much faster startup
    let client_clone = client.clone();
    let fallback_region = profile_region.clone();
    let futures: Vec<_> = buckets
        .into_iter()
        .map(|bucket| {
            let client_ref = client_clone.clone();
            let bucket_name = bucket.name.clone();
            let fallback = fallback_region.clone();
            async move {
                let region = match s3::client::get_bucket_region(&client_ref, &bucket_name).await {
                    Ok(r) => r,
                    Err(_) => fallback,
                };
                BucketWithRegion {
                    name: bucket.name,
                    owner: bucket.owner,
                    region,
                    creation_date: bucket.creation_date,
                    object_count: bucket.object_count,
                    total_size: bucket.total_size,
                    total_size_formatted: bucket.total_size_formatted,
                }
            }
        })
        .collect();

    let buckets_with_regions = futures::stream::iter(futures)
        .buffered(8)
        .collect::<Vec<_>>()
        .await;

    Ok(buckets_with_regions)
}

/// Get the region for a specific bucket
#[tauri::command]
pub async fn get_bucket_region(
    bucket_name: String,
    profile_state: State<'_, ProfileState>,
    s3_state: State<'_, S3State>,
) -> Result<String, String> {
    // Get active profile
    let profile_manager = profile_state.read().await;
    let active_profile = profile_manager
        .get_active_profile()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "No active profile selected".to_string())?;

    drop(profile_manager);

    if matches!(
        &active_profile.credential_type,
        crate::credentials::CredentialType::CustomEndpoint { .. }
    ) {
        let region = active_profile
            .region
            .clone()
            .unwrap_or_else(|| "us-east-1".to_string());
        let mut s3_manager = s3_state.write().await;
        s3_manager.set_bucket_region(&active_profile, &bucket_name, region.clone());
        return Ok(region);
    }

    // Get S3 client
    let mut s3_manager = s3_state.write().await;
    let client = s3_manager
        .get_client(&active_profile)
        .await
        .map_err(|e| e.to_string())?
        .clone();
    drop(s3_manager);

    // Get region
    s3::client::get_bucket_region(&client, &bucket_name)
        .await
        .map_err(|e| e.to_string())
}

/// Refresh the S3 client (clear cache)
#[tauri::command]
pub async fn refresh_s3_client(s3_state: State<'_, S3State>) -> Result<(), String> {
    let mut s3_manager = s3_state.write().await;
    s3_manager.clear_cache();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ceph_bucket_array_with_owner_and_stats() {
        let response: AdminBucketResponse = serde_json::from_slice(
            br#"[{
                "bucket":"photos",
                "owner":"tenant-user",
                "creation_time":"2026-12-07T08:00:00.000000Z",
                "usage":{
                    "rgw.main":{"size":1024,"num_objects":2},
                    "rgw.multimeta":{"size":512,"num_objects":1}
                }
            }]"#,
        )
        .unwrap();

        let AdminBucketResponse::List(mut buckets) = response else {
            panic!("expected Ceph's array response");
        };
        let bucket = admin_bucket_info(buckets.pop().unwrap(), "default");
        assert_eq!(bucket.name, "photos");
        assert_eq!(bucket.owner.as_deref(), Some("tenant-user"));
        assert_eq!(bucket.region, "default");
        assert_eq!(bucket.object_count, Some(3));
        assert_eq!(bucket.total_size, Some(1536));
        assert_eq!(bucket.total_size_formatted.as_deref(), Some("1.50 KB"));
    }

    #[test]
    fn parses_paginated_admin_bucket_response() {
        let response: AdminBucketResponse = serde_json::from_slice(
            br#"{
                "buckets":[{"bucket":"one","owner":"root","usage":{}}],
                "truncated":true,
                "marker":"next-page"
            }"#,
        )
        .unwrap();

        match response {
            AdminBucketResponse::Page {
                buckets,
                truncated,
                marker,
            } => {
                assert_eq!(buckets.len(), 1);
                assert!(truncated);
                assert_eq!(marker.as_deref(), Some("next-page"));
            }
            AdminBucketResponse::List(_) => panic!("expected paginated response"),
        }
    }
}
