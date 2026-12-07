use super::profiles::ProfileState;
use crate::credentials::{CredentialType, Profile};
use crate::error::{AppError, Result};
use aws_sdk_iam::error::DisplayErrorContext;
use aws_sdk_iam::Client;
use tauri::State;

static POLICY_WRITES: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

async fn selected_client(
    expected_profile_id: &str,
    profiles: &ProfileState,
) -> Result<(Profile, Client)> {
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

    let sdk = crate::s3::client::load_sdk_config(&profile, None).await;
    let mut builder = aws_sdk_iam::config::Builder::from(&sdk);
    if let CredentialType::CustomEndpoint { endpoint_url, .. } = &profile.credential_type {
        builder = builder.endpoint_url(crate::s3::client::normalize_endpoint_url(endpoint_url));
    }
    Ok((profile, Client::from_conf(builder.build())))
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
pub async fn list_iam_users(
    expected_profile_id: String,
    profile_state: State<'_, ProfileState>,
) -> Result<Vec<String>> {
    let (_, client) = selected_client(&expected_profile_id, &profile_state).await?;
    let mut users = Vec::new();
    let mut marker = None;
    loop {
        let output = request(
            "Could not list IAM users",
            client.list_users().set_marker(marker).send(),
        )
        .await?;
        users.extend(
            output
                .users()
                .iter()
                .map(|user| user.user_name().to_string()),
        );
        marker = output.marker().map(str::to_string);
        if marker.is_none() {
            break;
        }
    }
    users.sort_unstable();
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
    fn user_policy_must_be_a_json_object() {
        assert!(parse_policy(r#"{"Version":"2012-10-17","Statement":[]}"#).is_ok());
        assert!(parse_policy("[]").is_err());
        assert!(parse_policy("not json").is_err());
    }
}
