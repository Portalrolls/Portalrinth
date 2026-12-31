//! The Terracotta helper behind the LAN page: process ownership, the state
//! machine, and room hosting/joining, over the local HTTP API. See
//! `theseus::terracotta` for the protocol and the release handling.

use crate::api::Result;
use theseus::terracotta::{self, TerracottaState, TerracottaStatus};
use std::path::PathBuf;

pub fn init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("terracotta")
        .setup(|_app, _api| {
            tracing::info!("[boot] plugin terracotta setup enter");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            terracotta_status,
            terracotta_ensure,
            terracotta_download,
            terracotta_state,
            terracotta_host,
            terracotta_join,
            terracotta_reset,
            terracotta_quit,
            terracotta_stop,
            terracotta_binary_location,
        ])
        .build()
}

/// What the LAN page shows before deciding what to do next.
#[tauri::command]
pub async fn terracotta_status() -> Result<TerracottaStatus> {
    Ok(terracotta::status().await)
}

/// Makes sure a helper is running and returns the port it answers on,
/// downloading the release first when the binary is missing.
#[tauri::command]
pub async fn terracotta_ensure() -> Result<u16> {
    Ok(terracotta::ensure_running().await.map_err(anyhow::Error::msg)?)
}

/// Downloads the pinned release into the launcher's data directory and
/// returns where the helper binary ended up.
#[tauri::command]
pub async fn terracotta_download() -> Result<PathBuf> {
    Ok(terracotta::download_binary().await.map_err(anyhow::Error::msg)?)
}

/// The helper's current state machine position.
#[tauri::command]
pub async fn terracotta_state() -> Result<TerracottaState> {
    Ok(terracotta::state().await.map_err(anyhow::Error::msg)?)
}

/// Hosts a room for an open LAN world, under the given display name.
#[tauri::command]
pub async fn terracotta_host(player: Option<String>) -> Result<()> {
    Ok(terracotta::host(player).await.map_err(anyhow::Error::msg)?)
}

/// Joins a room by its invite code.
#[tauri::command]
pub async fn terracotta_join(room: String, player: Option<String>) -> Result<()> {
    Ok(terracotta::join(&room, player).await.map_err(anyhow::Error::msg)?)
}

/// Back to idle — "close the room" and "back".
#[tauri::command]
pub async fn terracotta_reset() -> Result<()> {
    Ok(terracotta::reset().await.map_err(anyhow::Error::msg)?)
}

/// Asks the helper to exit gracefully.
#[tauri::command]
pub async fn terracotta_quit() -> Result<()> {
    Ok(terracotta::quit().await.map_err(anyhow::Error::msg)?)
}

/// Stops a helper this launcher started, if one is ours to stop.
#[tauri::command]
pub async fn terracotta_stop() -> Result<()> {
    Ok(terracotta::stop_owned().await.map_err(anyhow::Error::msg)?)
}

/// Where the helper binary is expected on this machine.
#[tauri::command]
pub async fn terracotta_binary_location() -> Result<PathBuf> {
    Ok(terracotta::binary_location().await)
}

/// Stops the helper before the launcher exits, so no Terracotta process is
/// left behind in the task manager. Only a helper that is actually running
/// is asked to quit: `quit` would otherwise start (and even download) one
/// just to stop it, which has no business happening on the way out.
pub async fn shutdown_for_exit() {
    if terracotta::is_running().await {
        let _ = terracotta::quit().await;
    }
    let _ = terracotta::stop_owned().await;
}
