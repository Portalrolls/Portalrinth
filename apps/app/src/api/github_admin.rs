use crate::api::Result;
use serde::{Deserialize, Serialize};
use tauri::plugin::TauriPlugin;
use tauri::Runtime;
use std::sync::atomic::{AtomicBool, Ordering};

const GITHUB_CLIENT_ID: &str = "0v23liT8gYtYnpozaNGy";
const PORTALRINTH_OWNER_ID: u64 = 218108002;
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const CURRENT_USER_URL: &str = "https://api.github.com/user";
static ADMIN_AUTHORIZED: AtomicBool = AtomicBool::new(false);

const DEVICE_GRANT_TYPE: &str =
    "urn:ietf:params:oauth:grant-type:device_code";

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::<R>::new("github-admin")
        .invoke_handler(tauri::generate_handler![begin_login, poll_login, admin_status, logout])
        .build()
}

#[tauri::command]
fn admin_status() -> bool {
    ADMIN_AUTHORIZED.load(Ordering::Acquire)
}

#[tauri::command]
fn logout() {
    ADMIN_AUTHORIZED.store(false, Ordering::Release);
}

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceAuthorization {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Debug, Deserialize)]
struct AccessTokenResponse {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubUser {
    id: u64,
    login: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum LoginPollResult {
    Pending,
    SlowDown { interval: u64 },
    Authorized { login: String },
    Expired,
    Denied,
    NotAllowed,
}

fn client() -> Result<tauri_plugin_http::reqwest::Client> {
    Ok(tauri_plugin_http::reqwest::Client::builder()
        .user_agent("Portalrinth")
        .timeout(std::time::Duration::from_secs(15))
        .build()?)
}

async fn parse_json<T: serde::de::DeserializeOwned>(
    response: tauri_plugin_http::reqwest::Response,
) -> Result<T> {
    let body = response.bytes().await?;
    Ok(serde_json::from_slice(&body)?)
}

/// Starts GitHub's OAuth Device Flow. The device code is short-lived and is
/// used only to poll this authorization attempt; no access token is exposed
/// to the frontend or written to disk.
#[tauri::command]
async fn begin_login() -> Result<DeviceAuthorization> {
    let response = client()?
        .post(DEVICE_CODE_URL)
        .header(
            tauri_plugin_http::reqwest::header::ACCEPT,
            "application/json",
        )
        .form(&[
            ("client_id", GITHUB_CLIENT_ID),
            ("scope", "read:user"),
        ])
        .send()
        .await?
        .error_for_status()?;

    let response = parse_json::<DeviceCodeResponse>(response).await?;

    if response.verification_uri != "https://github.com/login/device" {
        return Err(anyhow::anyhow!(
            "GitHub returned an unexpected device verification URL"
        )
        .into());
    }

    Ok(DeviceAuthorization {
        device_code: response.device_code,
        user_code: response.user_code,
        verification_uri: response.verification_uri,
        expires_in: response.expires_in,
        interval: response.interval.max(5),
    })
}

/// Checks one Device Flow poll. Only the numeric GitHub account ID belonging
/// to the Portalrinth repository owner is accepted for admin access.
#[tauri::command]
async fn poll_login(device_code: String) -> Result<LoginPollResult> {
    if device_code.is_empty() || device_code.len() > 512 {
        return Err(anyhow::anyhow!("Invalid GitHub device authorization code").into());
    }

    let response = client()?
        .post(ACCESS_TOKEN_URL)
        .header(
            tauri_plugin_http::reqwest::header::ACCEPT,
            "application/json",
        )
        .form(&[
            ("client_id", GITHUB_CLIENT_ID),
            ("device_code", device_code.as_str()),
            ("grant_type", DEVICE_GRANT_TYPE),
        ])
        .send()
        .await?
        .error_for_status()?;

    let response = parse_json::<AccessTokenResponse>(response).await?;

    let Some(access_token) = response.access_token else {
        return match response.error.as_deref() {
            Some("authorization_pending") => Ok(LoginPollResult::Pending),
            Some("slow_down") => {
                Ok(LoginPollResult::SlowDown { interval: 5 })
            }
            Some("expired_token") => Ok(LoginPollResult::Expired),
            Some("access_denied") => Ok(LoginPollResult::Denied),
            Some(error) => Err(
                anyhow::anyhow!("GitHub Device Flow failed: {error}").into(),
            ),
            None => Err(anyhow::anyhow!(
                "GitHub returned an empty access token response"
            )
            .into()),
        };
    };

    let user_response = client()?
        .get(CURRENT_USER_URL)
        .bearer_auth(&access_token)
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await?
        .error_for_status()?;

    let user = parse_json::<GithubUser>(user_response).await?;

    // Drop the short-lived token immediately after identity verification.
    drop(access_token);

    if user.id != PORTALRINTH_OWNER_ID {
        tracing::warn!(
            github_user_id = user.id,
            github_login = %user.login,
            "Rejected GitHub admin authorization for a non-owner account"
        );
        return Ok(LoginPollResult::NotAllowed);
    }

    ADMIN_AUTHORIZED.store(true, Ordering::Release);
    Ok(LoginPollResult::Authorized { login: user.login })
}
