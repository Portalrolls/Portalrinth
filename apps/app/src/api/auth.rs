use crate::api::Result;
use anyhow::Context;
use theseus::ely_auth;
use chrono::{Duration, Utc};
use tauri::plugin::TauriPlugin;
use tauri::{Manager, Runtime, UserAttentionType};
use theseus::prelude::*;

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::<R>::new("auth")
    .setup(|_app, _api| {
        tracing::info!("[boot] plugin auth setup enter");
        Ok(())
    })
        .invoke_handler(tauri::generate_handler![
            check_reachable,
            login,
            remove_user,
            get_default_user,
            set_default_user,
            get_users,
            is_portalrinth_admin,
        ])
        .build()
}

/// Checks if the authentication servers are reachable.
#[tauri::command]
pub async fn check_reachable() -> Result<()> {
    minecraft_auth::check_reachable().await?;
    Ok(())
}

/// Authenticate a user with Hydra - part 1
/// This begins the authentication flow quasi-synchronously, returning a URL to visit (that the user will sign in at)
#[tauri::command]
pub async fn login<R: Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Option<Credentials>> {
    let flow = minecraft_auth::begin_login().await?;

    let start = Utc::now();

    if let Some(window) = app.get_webview_window("signin") {
        window.close()?;
    }

    let (browser_args, signin_data_dir) = crate::api::signin_webview(&app)?;

    // The builder is confined to this block: it is not Send, and the async
    // command below must be, so it must never live across an await point.
    let window = {
        let mut builder = tauri::WebviewWindowBuilder::new(
            &app,
            "signin",
            tauri::WebviewUrl::External(
                flow.auth_request_uri
                    .parse()
                    .context("error parsing auth redirect URL")?,
            ),
        )
        .title("Sign in with Microsoft")
        .always_on_top(true)
        .min_inner_size(500.0, 500.0)
        .inner_size(1000.0, 700.0)
        .focused(true)
        .center()
        .additional_browser_args(&browser_args);
        if let Some(dir) = signin_data_dir {
            builder = builder.data_directory(dir);
        }
        builder.build()?
    };

    window.request_user_attention(Some(UserAttentionType::Critical))?;

    while (Utc::now() - start) < Duration::minutes(10) {
        if window.title().is_err() {
            // user closed window, cancelling flow
            return Ok(None);
        }

        // Sisu flow redirects to `oauth20_desktop.srf` on success
        // (or to itself with `error=` on failure). We accept both so the
        // user gets a meaningful error instead of waiting 10 minutes.
        let url = window.url()?;
        if url
            .as_str()
            .starts_with("https://login.live.com/oauth20_desktop.srf")
        {
            let pairs: std::collections::HashMap<_, _> =
                url.query_pairs().into_owned().collect();

            if let Some(code) = pairs.get("code") {
                window.close()?;
                let val = minecraft_auth::finish_login(code, flow).await?;
                return Ok(Some(val));
            }

            if let Some(err) = pairs.get("error") {
                let desc =
                    pairs.get("error_description").cloned().unwrap_or_default();
                window.close()?;
                return Err(anyhow::anyhow!(format!(
                    "Microsoft sign-in failed: {err} ({desc})"
                ))
                .into());
            }
        }

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    window.close()?;
    Ok(None)
}

#[tauri::command]
pub async fn remove_user(user: uuid::Uuid) -> Result<()> {
    Ok(minecraft_auth::remove_user(user).await?)
}

#[tauri::command]
pub async fn get_default_user() -> Result<Option<uuid::Uuid>> {
    Ok(minecraft_auth::get_default_user().await?)
}

#[tauri::command]
pub async fn set_default_user(user: uuid::Uuid) -> Result<()> {
    Ok(minecraft_auth::set_default_user(user).await?)
}

/// Get a copy of the list of all user credentials
#[tauri::command]
pub async fn get_users() -> Result<Vec<Credentials>> {
    Ok(minecraft_auth::users().await?)
}

/// Account names are checked only after reading profiles from credentials
/// previously authenticated by Microsoft or Ely.by. The UI never grants access.
const PORTALRINTH_MICROSOFT_ADMINS: &[&str] = &["Portalrolls", "MEM4UK1"];
const PORTALRINTH_ELY_ADMINS: &[&str] = &["Timur_play3026", "TatsyaHashira7"];

fn is_admin_name(username: &str, allowed: &[&str]) -> bool {
    allowed.iter().any(|name| username.eq_ignore_ascii_case(name))
}

/// Checks saved, authenticated Microsoft Java and Ely.by accounts. Microsoft
/// names come from the online Minecraft profile; Ely.by names come from the
/// selected profile stored after a successful Ely.by authentication.
#[tauri::command]
pub async fn is_portalrinth_admin() -> Result<bool> {
    for credentials in minecraft_auth::users().await? {
        if credentials.refresh_token.is_empty() {
            continue;
        }

        if let Some(profile) = credentials.online_profile().await
            && is_admin_name(&profile.name, PORTALRINTH_MICROSOFT_ADMINS)
        {
            return Ok(true);
        }
    }

    for credentials in ely_auth::users().await? {
        if !is_admin_name(&credentials.username, PORTALRINTH_ELY_ADMINS) {
            continue;
        }
        // The local database is not proof: its username and uuid must be the
        // pairing Ely.by itself keeps for that name. Editing the stored rows -
        // a name, a uuid, both - no longer borrows an admin's identity, and
        // the check still costs one small unauthenticated GET.
        if let Some(server_id) = ely_auth::profile_id_by_name(&credentials.username).await
            && server_id == credentials.uuid
        {
            return Ok(true);
        }
    }

    Ok(false)
}

#[cfg(test)]
mod portalrinth_admin_tests {
    use super::{is_admin_name, PORTALRINTH_ELY_ADMINS, PORTALRINTH_MICROSOFT_ADMINS};

    #[test]
    fn microsoft_admin_allowlist_is_case_insensitive() {
        assert!(is_admin_name("MEM4UK1", PORTALRINTH_MICROSOFT_ADMINS));
        assert!(is_admin_name("portalrolls", PORTALRINTH_MICROSOFT_ADMINS));
        assert!(!is_admin_name("Timur_play3026", PORTALRINTH_MICROSOFT_ADMINS));
    }

    #[test]
    fn ely_admin_allowlist_is_case_insensitive() {
        assert!(is_admin_name("Timur_play3026", PORTALRINTH_ELY_ADMINS));
        assert!(is_admin_name("TatsyaHashira7", PORTALRINTH_ELY_ADMINS));
        assert!(!is_admin_name("MEM4UK1", PORTALRINTH_ELY_ADMINS));
    }
}
