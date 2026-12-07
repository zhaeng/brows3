use super::profiles::ProfileState;
use crate::credentials::{CredentialType, Profile};
use crate::error::{AppError, Result};
use aws_credential_types::provider::ProvideCredentials;
use aws_sdk_iam::error::DisplayErrorContext;
use aws_sdk_iam::Client;
use aws_sigv4::http_request::{
    sign, SignableBody, SignableRequest, SigningParams, SigningSettings,
};
use aws_sigv4::sign::v4;
use futures::StreamExt;
use reqwest::header::{HeaderName, HeaderValue, ACCEPT};
use std::time::{Duration, SystemTime};
use tauri::State;

static POLICY_WRITES: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

async fn selected_profile(expected_profile_id: &str, profiles: &ProfileState) -> Result<Profile> {
    let profile = profiles
        .read()
        .await
        .get_active_profile()
        .await?
        .ok_or_else(|| AppError::ProfileNotFound("No active profile selected".into()))?;
    if profile.id != expected_profile_id {
        return Err(AppError::ConfigError(
            "The active profile changed. Reopen the user management page.".into(),
        ));
    }

    Ok(profile)
}

async fn selected_client(
    expected_profile_id: &str,
    profiles: &ProfileState,
) -> Result<(Profile, Client)> {
    let profile = selected_profile(expected_profile_id, profiles).await?;

    let sdk = crate::s3::client::load_sdk_config(&profile, None).await;
    let mut builder = aws_sdk_iam::config::Builder::from(&sdk);
    if let CredentialType::CustomEndpoint { endpoint_url, .. } = &profile.credential_type {
        builder = builder.endpoint_url(crate::s3::client::normalize_endpoint_url(endpoint_url));
    }
    Ok((profile, Client::from_conf(builder.build())))
}

fn admin_url(endpoint: &str, path: &str) -> Result<url::Url> {
    let mut url = url::Url::parse(endpoint)
        .map_err(|error| AppError::ConfigError(format!("Invalid Ceph RGW endpoint: {error}")))?;
    let base = url.path().trim_end_matches('/');
    url.set_path(&format!("{base}/admin/{path}"));
    url.set_query(Some("format=json"));
    Ok(url)
}

async fn admin_get(profile: &Profile, path: &str) -> Result<Vec<u8>> {
    const MAX_RESPONSE: usize = 8 * 1024 * 1024;

    let sdk = crate::s3::client::load_sdk_config(profile, None).await;
    let endpoint = match &profile.credential_type {
        CredentialType::CustomEndpoint { endpoint_url, .. } => {
            crate::s3::client::normalize_endpoint_url(endpoint_url)
        }
        _ => sdk.endpoint_url().map(str::to_owned).ok_or_else(|| {
            AppError::ConfigError("Ceph Admin Ops requires a custom RGW endpoint profile.".into())
        })?,
    };
    let provider = sdk.credentials_provider().ok_or_else(|| {
        AppError::InvalidCredentials("No credential provider is available for this profile.".into())
    })?;
    let credentials = provider.provide_credentials().await.map_err(|error| {
        AppError::InvalidCredentials(format!("Could not load profile credentials: {error}"))
    })?;
    let identity = credentials.into();
    let url = admin_url(&endpoint, path)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| AppError::RgwAdminError(error.to_string()))?;
    let mut request = http
        .get(url)
        .header(ACCEPT, "application/json")
        .build()
        .map_err(|error| AppError::RgwAdminError(error.to_string()))?;

    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_owned(), value.to_owned()))
        })
        .collect();
    let signable = SignableRequest::new(
        request.method().as_str(),
        request.url().as_str(),
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::UnsignedPayload,
    )
    .map_err(|error| AppError::RgwAdminError(format!("Could not prepare request: {error}")))?;
    let settings = SigningSettings::default();
    let params: SigningParams<'_> = v4::SigningParams::builder()
        .identity(&identity)
        .region("default")
        .name("s3")
        .time(SystemTime::now())
        .settings(settings)
        .build()
        .map_err(|error| AppError::RgwAdminError(format!("Could not sign request: {error}")))?
        .into();
    let (instructions, _) = sign(signable, &params)
        .map_err(|error| AppError::RgwAdminError(format!("Could not sign request: {error}")))?
        .into_parts();
    for (name, value) in instructions.headers() {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
            AppError::RgwAdminError(format!("Invalid signed header name: {error}"))
        })?;
        let value = HeaderValue::from_str(value).map_err(|error| {
            AppError::RgwAdminError(format!("Invalid signed header value: {error}"))
        })?;
        request.headers_mut().insert(name, value);
    }

    let response = http
        .execute(request)
        .await
        .map_err(|error| AppError::RgwAdminError(format!("Request failed: {error}")))?;
    let status = response.status();
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE as u64)
    {
        return Err(AppError::RgwAdminError(
            "The Admin Ops response is too large.".into(),
        ));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            AppError::RgwAdminError(format!("Could not read response: {error}"))
        })?;
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE {
            return Err(AppError::RgwAdminError(
                "The Admin Ops response is too large.".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        let message = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|value| {
                let code = value.get("Code").and_then(serde_json::Value::as_str)?;
                let message = value
                    .get("Message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                Some(format!("{code}: {message}"))
            })
            .unwrap_or_else(|| String::from_utf8_lossy(&body).trim().to_owned());
        return Err(AppError::RgwAdminError(format!(
            "HTTP {}: {}",
            status.as_u16(),
            if message.is_empty() {
                "request rejected"
            } else {
                &message
            }
        )));
    }
    Ok(body)
}

async fn request<T, E: std::error::Error + 'static>(
    action: &str,
    future: impl std::future::Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(120), future)
        .await
        .map_err(|_| {
            AppError::IamError(format!(
                "{action} timed out. Check the IAM endpoint and refresh before retrying."
            ))
        })?
        .map_err(|error| AppError::IamError(format!("{action}: {}", DisplayErrorContext(&error))))
}

async fn read_user_policy(client: &Client, user_name: &str, policy_name: &str) -> Result<String> {
    let output = request(
        "Could not read user policy",
        client
            .get_user_policy()
            .user_name(user_name)
            .policy_name(policy_name)
            .send(),
    )
    .await?;
    Ok(output.policy_document().to_string())
}

fn parse_policy(policy: &str) -> Result<serde_json::Value> {
    if policy.len() > 128 * 1024 {
        return Err(AppError::ConfigError(
            "User policies must be at most 128 KB.".into(),
        ));
    }
    let value: serde_json::Value = serde_json::from_str(policy)
        .map_err(|error| AppError::ConfigError(format!("Invalid policy JSON: {error}")))?;
    if !value.is_object() {
        return Err(AppError::ConfigError(
            "A user policy must be a JSON object.".into(),
        ));
    }
    Ok(value)
}

#[tauri::command]
pub async fn list_rgw_users(
    expected_profile_id: String,
    profile_state: State<'_, ProfileState>,
) -> Result<Vec<String>> {
    let profile = selected_profile(&expected_profile_id, &profile_state).await?;
    let body = admin_get(&profile, "metadata/user").await?;
    let mut users: Vec<String> = serde_json::from_slice(&body).map_err(|error| {
        AppError::RgwAdminError(format!("Could not decode the user list: {error}"))
    })?;
    users.retain(|user| !user.trim().is_empty());
    users.sort_unstable();
    users.dedup();
    Ok(users)
}

#[tauri::command]
pub async fn list_user_policies(
    user_name: String,
    expected_profile_id: String,
    profile_state: State<'_, ProfileState>,
) -> Result<Vec<String>> {
    let (_, client) = selected_client(&expected_profile_id, &profile_state).await?;
    let mut policies = Vec::new();
    let mut marker = None;
    loop {
        let output = request(
            "Could not list user policies",
            client
                .list_user_policies()
                .user_name(&user_name)
                .set_marker(marker)
                .send(),
        )
        .await?;
        policies.extend(output.policy_names().iter().cloned());
        marker = output.marker().map(str::to_string);
        if marker.is_none() {
            break;
        }
    }
    policies.sort_unstable();
    Ok(policies)
}

#[tauri::command]
pub async fn get_user_policy(
    user_name: String,
    policy_name: String,
    expected_profile_id: String,
    profile_state: State<'_, ProfileState>,
) -> Result<String> {
    let (_, client) = selected_client(&expected_profile_id, &profile_state).await?;
    read_user_policy(&client, &user_name, &policy_name).await
}

#[tauri::command]
pub async fn put_user_policy(
    user_name: String,
    policy_name: String,
    policy: String,
    expected_policy: String,
    expected_profile_id: String,
    profile_state: State<'_, ProfileState>,
) -> Result<()> {
    let (_, client) = selected_client(&expected_profile_id, &profile_state).await?;
    let new_value = parse_policy(&policy)?;
    let expected_value = parse_policy(&expected_policy)?;
    let _write = POLICY_WRITES.lock().await;
    let current = read_user_policy(&client, &user_name, &policy_name).await?;
    if parse_policy(&current)? != expected_value {
        return Err(AppError::ConfigError(
            "The user policy changed since it was opened. Reload it before saving.".into(),
        ));
    }
    request(
        "Could not save user policy",
        client
            .put_user_policy()
            .user_name(user_name)
            .policy_name(policy_name)
            .policy_document(new_value.to_string())
            .send(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_endpoint_preserves_custom_base_path() {
        assert_eq!(
            admin_url("http://localhost:8080/gateway/", "metadata/user")
                .unwrap()
                .as_str(),
            "http://localhost:8080/gateway/admin/metadata/user?format=json"
        );
    }

    #[test]
    fn user_policy_must_be_a_json_object() {
        assert!(parse_policy(r#"{"Version":"2012-10-17","Statement":[]}"#).is_ok());
        assert!(parse_policy("[]").is_err());
        assert!(parse_policy("not json").is_err());
    }
}
