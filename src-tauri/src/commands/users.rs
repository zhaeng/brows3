use super::profiles::ProfileState;
use crate::credentials::{CredentialType, Profile};
use crate::error::{AppError, Result};
use aws_credential_types::provider::ProvideCredentials;
use aws_sigv4::http_request::{
    sign, SignableBody, SignableRequest, SigningParams, SigningSettings,
};
use aws_sigv4::sign::v4;
use futures::StreamExt;
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::header::{HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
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
    if !profile.has_global_admin_access() {
        return Err(AppError::ConfigError(
            "User management is available only when this custom S3 profile is marked as a global administrator.".into(),
        ));
    }

    Ok(profile)
}

fn admin_url(endpoint: &str, path: &str, parameters: &[(&str, &str)]) -> Result<url::Url> {
    let mut url = url::Url::parse(endpoint)
        .map_err(|error| AppError::ConfigError(format!("Invalid Ceph RGW endpoint: {error}")))?;
    let base = url.path().trim_end_matches('/');
    url.set_path(&format!("{base}/admin/{path}"));
    {
        let mut query = url.query_pairs_mut();
        query.clear().append_pair("format", "json");
        for (name, value) in parameters {
            query.append_pair(name, value);
        }
    }
    Ok(url)
}

fn xml_values(body: &[u8], wanted: &[u8]) -> Result<Vec<String>> {
    let mut reader = Reader::from_reader(body);
    reader.config_mut().trim_text(true);
    let mut current: Option<String> = None;
    let mut values = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) if element.local_name().as_ref() == wanted => {
                current = Some(String::new());
            }
            Ok(Event::End(element)) => {
                if element.local_name().as_ref() == wanted {
                    let encoded = current.take().unwrap_or_default();
                    let value = quick_xml::escape::unescape(&encoded).map_err(|error| {
                        AppError::IamError(format!("Could not decode the IAM response: {error}"))
                    })?;
                    values.push(value.into_owned());
                }
            }
            Ok(Event::Text(text)) if current.is_some() => {
                let decoded = text.decode().map_err(|error| {
                    AppError::IamError(format!("Could not decode the IAM response: {error}"))
                })?;
                current.as_mut().unwrap().push_str(&decoded);
            }
            Ok(Event::GeneralRef(reference)) if current.is_some() => {
                let reference = reference.decode().map_err(|error| {
                    AppError::IamError(format!("Could not decode the IAM response: {error}"))
                })?;
                let current = current.as_mut().unwrap();
                current.push('&');
                current.push_str(&reference);
                current.push(';');
            }
            Ok(Event::CData(text)) if current.is_some() => {
                let decoded = text.decode().map_err(|error| {
                    AppError::IamError(format!("Could not decode the IAM response: {error}"))
                })?;
                current.as_mut().unwrap().push_str(&decoded);
            }
            Ok(Event::Eof) => break,
            Err(error) => {
                return Err(AppError::IamError(format!(
                    "Could not parse the IAM response: {error}"
                )))
            }
            _ => {}
        }
    }
    Ok(values)
}

async fn iam_request(profile: &Profile, parameters: &[(&str, &str)]) -> Result<Vec<u8>> {
    const MAX_RESPONSE: usize = 1024 * 1024;

    let sdk = crate::s3::client::load_sdk_config(profile, None).await;
    let endpoint = match &profile.credential_type {
        CredentialType::CustomEndpoint { endpoint_url, .. } => {
            crate::s3::client::normalize_endpoint_url(endpoint_url)
        }
        _ => sdk.endpoint_url().map(str::to_owned).ok_or_else(|| {
            AppError::ConfigError("IAM policy management requires an endpoint URL.".into())
        })?,
    };
    let provider = sdk.credentials_provider().ok_or_else(|| {
        AppError::InvalidCredentials("No credential provider is available for this profile.".into())
    })?;
    let credentials = provider.provide_credentials().await.map_err(|error| {
        AppError::InvalidCredentials(format!("Could not load profile credentials: {error}"))
    })?;
    let identity = credentials.into();
    let region = sdk
        .region()
        .map(|region| region.as_ref())
        .unwrap_or("default");
    let body = {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer.append_pair("Version", "2010-05-08");
        for (name, value) in parameters {
            serializer.append_pair(name, value);
        }
        serializer.finish()
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| AppError::IamError(error.to_string()))?;
    let mut request = http
        .post(endpoint)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body.clone())
        .build()
        .map_err(|error| AppError::IamError(error.to_string()))?;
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
        SignableBody::Bytes(body.as_bytes()),
    )
    .map_err(|error| AppError::IamError(format!("Could not prepare IAM request: {error}")))?;
    let settings = SigningSettings::default();
    let params: SigningParams<'_> = v4::SigningParams::builder()
        .identity(&identity)
        .region(region)
        .name("iam")
        .time(SystemTime::now())
        .settings(settings)
        .build()
        .map_err(|error| AppError::IamError(format!("Could not sign IAM request: {error}")))?
        .into();
    let (instructions, _) = sign(signable, &params)
        .map_err(|error| AppError::IamError(format!("Could not sign IAM request: {error}")))?
        .into_parts();
    for (name, value) in instructions.headers() {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| AppError::IamError(format!("Invalid signed header name: {error}")))?;
        let value = HeaderValue::from_str(value)
            .map_err(|error| AppError::IamError(format!("Invalid signed header value: {error}")))?;
        request.headers_mut().insert(name, value);
    }

    let response = http
        .execute(request)
        .await
        .map_err(|error| AppError::IamError(format!("IAM request failed: {error}")))?;
    let status = response.status();
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE as u64)
    {
        return Err(AppError::IamError("The IAM response is too large.".into()));
    }
    let mut response_body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| AppError::IamError(format!("Could not read IAM response: {error}")))?;
        if response_body.len().saturating_add(chunk.len()) > MAX_RESPONSE {
            return Err(AppError::IamError("The IAM response is too large.".into()));
        }
        response_body.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        let code = xml_values(&response_body, b"Code")?
            .into_iter()
            .next()
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        let message = xml_values(&response_body, b"Message")?
            .into_iter()
            .next()
            .unwrap_or_default();
        return Err(AppError::IamError(if message.is_empty() {
            code
        } else {
            format!("{code}: {message}")
        }));
    }
    Ok(response_body)
}

pub(crate) async fn admin_get(
    profile: &Profile,
    path: &str,
    parameters: &[(&str, &str)],
) -> Result<Vec<u8>> {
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
    let url = admin_url(&endpoint, path, parameters)?;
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

async fn read_user_policy(profile: &Profile, user_name: &str, policy_name: &str) -> Result<String> {
    let body = iam_request(
        profile,
        &[
            ("Action", "GetUserPolicy"),
            ("UserName", user_name),
            ("PolicyName", policy_name),
        ],
    )
    .await?;
    let encoded = xml_values(&body, b"PolicyDocument")?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::IamError("The IAM response has no policy document.".into()))?;
    urlencoding::decode(&encoded)
        .map(|value| value.into_owned())
        .map_err(|error| {
            AppError::IamError(format!("Could not decode the policy document: {error}"))
        })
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
    let body = admin_get(&profile, "metadata/user", &[]).await?;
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
    let profile = selected_profile(&expected_profile_id, &profile_state).await?;
    let mut policies = Vec::new();
    let mut marker: Option<String> = None;
    loop {
        let mut parameters = vec![("Action", "ListUserPolicies"), ("UserName", &user_name)];
        if let Some(value) = marker.as_deref() {
            parameters.push(("Marker", value));
        }
        let body = iam_request(&profile, &parameters).await?;
        policies.extend(xml_values(&body, b"member")?);
        let truncated = xml_values(&body, b"IsTruncated")?
            .into_iter()
            .next()
            .is_some_and(|value| value.eq_ignore_ascii_case("true"));
        marker = xml_values(&body, b"Marker")?.into_iter().next();
        if !truncated {
            break;
        }
        if marker.is_none() {
            return Err(AppError::IamError(
                "IAM marked the policy list as truncated but returned no marker.".into(),
            ));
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
    let profile = selected_profile(&expected_profile_id, &profile_state).await?;
    read_user_policy(&profile, &user_name, &policy_name).await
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
    let profile = selected_profile(&expected_profile_id, &profile_state).await?;
    let new_value = parse_policy(&policy)?;
    let expected_value = parse_policy(&expected_policy)?;
    let _write = POLICY_WRITES.lock().await;
    let current = read_user_policy(&profile, &user_name, &policy_name).await?;
    if parse_policy(&current)? != expected_value {
        return Err(AppError::ConfigError(
            "The user policy changed since it was opened. Reload it before saving.".into(),
        ));
    }
    let policy_document = new_value.to_string();
    iam_request(
        &profile,
        &[
            ("Action", "PutUserPolicy"),
            ("UserName", &user_name),
            ("PolicyName", &policy_name),
            ("PolicyDocument", &policy_document),
        ],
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
            admin_url("http://localhost:8080/gateway/", "metadata/user", &[])
                .unwrap()
                .as_str(),
            "http://localhost:8080/gateway/admin/metadata/user?format=json"
        );
    }

    #[test]
    fn admin_endpoint_encodes_query_parameters() {
        assert_eq!(
            admin_url(
                "http://localhost:8080",
                "bucket",
                &[("stats", "true"), ("marker", "a bucket")],
            )
            .unwrap()
            .as_str(),
            "http://localhost:8080/admin/bucket?format=json&stats=true&marker=a+bucket"
        );
    }

    #[test]
    fn user_policy_must_be_a_json_object() {
        assert!(parse_policy(r#"{"Version":"2012-10-17","Statement":[]}"#).is_ok());
        assert!(parse_policy("[]").is_err());
        assert!(parse_policy("not json").is_err());
    }

    #[test]
    fn parses_ceph_iam_response_metadata_before_result() {
        let body = br#"<ListUserPoliciesResponse xmlns="https://iam.amazonaws.com/doc/2010-05-08/">
            <ResponseMetadata><RequestId>request-id</RequestId></ResponseMetadata>
            <ListUserPoliciesResult>
                <PolicyNames><member>data-access-v1</member></PolicyNames>
                <IsTruncated>false</IsTruncated>
            </ListUserPoliciesResult>
        </ListUserPoliciesResponse>"#;

        assert_eq!(xml_values(body, b"member").unwrap(), vec!["data-access-v1"]);
        assert_eq!(xml_values(body, b"IsTruncated").unwrap(), vec!["false"]);
    }

    #[test]
    fn parses_and_unescapes_policy_document() {
        let body = br#"<GetUserPolicyResponse><ResponseMetadata />
            <GetUserPolicyResult>
                <PolicyDocument>%7B%22Statement%22%3A%5B%5D%7D</PolicyDocument>
            </GetUserPolicyResult>
        </GetUserPolicyResponse>"#;
        let encoded = xml_values(body, b"PolicyDocument")
            .unwrap()
            .into_iter()
            .next()
            .unwrap();

        assert_eq!(
            urlencoding::decode(&encoded).unwrap(),
            r#"{"Statement":[]}"#
        );
    }
}
