//! Terracotta (https://zkitefly.github.io/Terracotta/) — the service behind
//! the launcher's LAN page.
//!
//! Terracotta is a small local helper that carries Minecraft worlds over an
//! EasyTier mesh: whoever hosts a world gets an invite code, and everybody who
//! joins with that code reaches the world as if it sat on their own network.
//! The helper talks HTTP on 127.0.0.1 only; this module owns its process and
//! walks its state machine, so the UI only has to ask and render.
//!
//! Integration contract (HTTP API guide, v0.4.2):
//! - the process is started as `terracotta --hmcl <file>`; once the HTTP
//!   service is up, the file holds `{"port": <port>}`;
//! - an already running instance advertises itself with a two-byte big-endian
//!   port in `terracotta.lock` inside its data directory, so a second caller
//!   attaches instead of spawning a rival process;
//! - every endpoint is a GET on `http://127.0.0.1:{port}`: `/meta`, `/state`
//!   (the state machine), `/state/scanning` (host a room), `/state/guesting`
//!   (join one), `/state/ide` (back to idle) and `/panic?peaceful=true`
//!   (graceful exit).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::state::DirectoryInfo;
use crate::util::fetch::DOWNLOAD_REQWEST_CLIENT;

/// The release the launcher downloads when Terracotta is missing.
const RELEASE_TAG: &str = "v0.4.2";
const RELEASE_VERSION: &str = "0.4.2";

/// Where the release asset for a `terracotta-{version}-{platform}-pkg.tar.gz`
/// is served from.
const RELEASE_URL: &str = "https://github.com/burningtnt/Terracotta/releases/download";

/// The helper process this launcher started, if any.
static OWNED_PROCESS: Mutex<Option<OwnedProcess>> = Mutex::const_new(None);

/// The port a running helper was last seen answering on.
static KNOWN_PORT: Mutex<Option<u16>> = Mutex::const_new(None);

/// Set while a download is under way, so two callers do not fetch at once.
static DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// Serializes helper startups. Every `/state` poll goes through
/// `ensure_running`, and two callers asking at the same moment used to be
/// able to spawn rival helper processes.
static STARTING: Mutex<()> = Mutex::const_new(());

/// One helper process this launcher started itself.
struct OwnedProcess {
    child: Child,
    /// The `--hmcl` handshake file, removed again when the process is stopped.
    handshake: PathBuf,
}

/// What the LAN page needs to know about the helper before it can do anything.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TerracottaStatus {
    /// The helper binary is present in the launcher's data directory.
    pub installed: bool,
    /// A helper is answering on a port right now (ours or somebody else's).
    pub running: bool,
    /// The port the HTTP API answers on, when known.
    pub port: Option<u16>,
    /// The version the helper reports, when it is running.
    pub version: Option<String>,
    /// A release is being downloaded right now.
    pub downloading: bool,
}

/// The helper's state machine, as the `/state` endpoint reports it.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TerracottaState {
    /// `waiting`, `host-scanning`, `host-starting`, `host-ok`,
    /// `guest-connecting`, `guest-starting`, `guest-ok` or `exception`.
    pub state: String,
    /// Monotonic change counter; pollers skip responses whose index has not
    /// grown.
    pub index: u64,
    /// Room invite code (`U/NNNN-NNNN-NNNN-NNNN`) once a room exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// Direct address a guest can connect to once they are in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// NAT difficulty estimate for a joining guest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<String>,
    /// Exception type (0-5), only in the `exception` state.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub exception_type: Option<u32>,
    /// Everything else the helper put in the response (profiles, and so on).
    #[serde(flatten)]
    pub extra: Value,
}

fn http() -> &'static reqwest::Client {
    &DOWNLOAD_REQWEST_CLIENT
}

/// Where the launcher keeps the helper binary. The store directory is part of
/// the launcher's own data, which survives updates and needs no admin rights.
fn helper_dir() -> PathBuf {
    DirectoryInfo::global_handle_if_ready()
        .map(|directories| directories.store_dir().join("terracotta"))
        .unwrap_or_else(std::env::temp_dir)
}

fn binary_path() -> PathBuf {
    let name = if cfg!(windows) { "terracotta.exe" } else { "terracotta" };
    helper_dir().join(name)
}

/// The release asset that matches the machine this runs on.
fn asset_name() -> Result<String, String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "arm64",
        other => return Err(format!("unsupported architecture: {other}")),
    };
    let platform = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        "linux" => "linux",
        other => return Err(format!("unsupported platform: {other}")),
    };
    Ok(format!("terracotta-{RELEASE_VERSION}-{platform}-{arch}-pkg.tar.gz"))
}

/// Terracotta's data directory, where `terracotta.lock` appears when a helper
/// of any origin is running: `~/terracotta` on macOS, the system temp
/// directory elsewhere.
fn lock_file() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|home| home.join("terracotta").join("terracotta.lock"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(std::env::temp_dir().join("terracotta").join("terracotta.lock"))
    }
}

async fn read_lock_port() -> Option<u16> {
    let bytes = fs::read(lock_file()?).await.ok()?;
    if bytes.len() < 2 {
        return None;
    }
    let port = u16::from_be_bytes([bytes[0], bytes[1]]);
    (port > 0).then_some(port)
}

async fn get(port: u16, path: &str) -> Result<Value, String> {
    let url = format!("http://127.0.0.1:{port}{path}");
    let response = http()
        .get(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|error| format!("Terracotta {path} request failed: {error}"))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("Terracotta {path} answered HTTP {status}"));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|error| format!("Terracotta {path} sent bad JSON: {error}"))
}

/// Whether a helper answers on this port, and which version it runs.
async fn probe(port: u16) -> Option<String> {
    let meta = get(port, "/meta").await.ok()?;
    meta.get("version").and_then(Value::as_str).map(String::from)
}

/// Whether the helper binary is in place.
pub async fn is_installed() -> bool {
    fs::metadata(binary_path()).await.is_ok()
}

/// The port a running helper answers on, if any is known right now.
async fn find_running() -> Option<u16> {
    if let Some(port) = *KNOWN_PORT.lock().await
        && probe(port).await.is_some()
    {
        return Some(port);
    }
    let port = read_lock_port().await?;
    if probe(port).await.is_some() {
        *KNOWN_PORT.lock().await = Some(port);
        Some(port)
    } else {
        None
    }
}

/// What the LAN page shows before deciding what to do next.
pub async fn status() -> TerracottaStatus {
    let installed = is_installed().await;
    let mut running = false;
    let mut version = None;
    let mut port = None;
    if let Some(found) = find_running().await {
        running = true;
        version = probe(found).await;
        port = Some(found);
    }
    TerracottaStatus {
        installed,
        running,
        port,
        version,
        downloading: DOWNLOADING.load(Ordering::Relaxed),
    }
}

/// Downloads the release archive and unpacks the helper binary into place.
/// The archive ships exactly one program, so whichever executable-looking
/// entry it contains is picked rather than trusting one name.
pub async fn download_binary() -> Result<PathBuf, String> {
    if DOWNLOADING.swap(true, Ordering::Relaxed) {
        return Err("Terracotta download is already in progress".to_string());
    }
    let result = download_binary_inner().await;
    DOWNLOADING.store(false, Ordering::Relaxed);
    result
}

async fn download_binary_inner() -> Result<PathBuf, String> {
    let asset = asset_name()?;
    let url = format!("{RELEASE_URL}/{RELEASE_TAG}/{asset}");
    let dir = helper_dir();
    fs::create_dir_all(&dir)
        .await
        .map_err(|error| format!("could not create {dir:?}: {error}"))?;

    let response = http()
        .get(&url)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(|error| format!("could not download {url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("{url} answered HTTP {}", response.status()));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("could not read {url}: {error}"))?;

    // gunzip + untar straight into the helper directory
    let gz = flate2::read::GzDecoder::new(&bytes[..]);
    let mut archive = tar::Archive::new(gz);
    archive
        .unpack(&dir)
        .map_err(|error| format!("could not unpack {asset} from {url}: {error}"))?;

    let mut found: Option<PathBuf> = None;
    let mut entries = fs::read_dir(&dir)
        .await
        .map_err(|error| format!("could not list {dir:?}: {error}"))?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let is_program = if cfg!(windows) {
            name.ends_with(".exe")
        } else {
            !name.ends_with(".tar.gz") && !name.contains("readme") && !name.contains("license")
        };
        if is_program && found.is_none() {
            found = Some(path);
        }
    }
    let Some(found) = found else {
        return Err(format!("{asset} from {url} did not contain the helper binary"));
    };
    let target = binary_path();
    if found != target {
        if fs::rename(&found, &target).await.is_err() {
            fs::copy(&found, &target)
                .await
                .map_err(|error| format!("could not move {found:?} into place: {error}"))?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).await;
    }
    Ok(target)
}

/// Makes sure a helper is running and returns the port it answers on. A
/// helper somebody else started (the lock file says so) is reused rather than
/// fought with; only the launcher's own copy is tracked for shutdown.
pub async fn ensure_running() -> Result<u16, String> {
    if let Some(port) = find_running().await {
        return Ok(port);
    }

    // One starter at a time, with a re-check under the lock: whoever waited
    // while another caller started the helper finds it here instead of
    // spawning a rival process.
    let _start = STARTING.lock().await;
    if let Some(port) = find_running().await {
        return Ok(port);
    }

    let binary = binary_path();
    if !fs::metadata(&binary).await.is_ok() {
        download_binary().await?;
    }

    let dir = helper_dir();
    fs::create_dir_all(&dir)
        .await
        .map_err(|error| format!("could not create {dir:?}: {error}"))?;

    // A helper this launcher started earlier may have died without being
    // reaped. Forget it here, so the fresh process below is the one tracked
    // for shutdown instead of a zombie nobody can stop.
    let owned_dead = {
        let mut owned = OWNED_PROCESS.lock().await;
        let dead = match owned.as_mut() {
            Some(process) => matches!(process.child.try_wait(), Ok(Some(_))),
            None => false,
        };
        if dead {
            if let Some(process) = owned.take() {
                let _ = fs::remove_file(&process.handshake).await;
            }
        }
        dead
    };
    if owned_dead {
        *KNOWN_PORT.lock().await = None;
    }

    let handshake = dir.join("portalrinth.handshake.json");
    let _ = fs::remove_file(&handshake).await;

    let mut command = Command::new(&binary);
    command.arg("--hmcl").arg(&handshake);
    command.current_dir(&dir);
    // A helper abandoned on an error path must not outlive this function.
    command.kill_on_drop(true);
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Keep the helper's console out of the player's face (CREATE_NO_WINDOW).
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("could not start {binary:?}: {error}"))?;

    // Whatever the helper prints while coming up is the only clue it gives
    // when it does not come up (a missing DLL, an antivirus bite, a blocked
    // port), so the last lines are kept for the error message below.
    let stderr_lines = Arc::new(Mutex::new(Vec::<String>::new()));
    if let Some(stderr) = child.stderr.take() {
        let kept = stderr_lines.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            loop {
                match reader.next_line().await {
                    Ok(Some(line)) => {
                        let mut lines = kept.lock().await;
                        lines.push(line);
                        if lines.len() > 20 {
                            lines.remove(0);
                        }
                    }
                    _ => break,
                }
            }
        });
    }

    // The handshake file appears once the HTTP service is up (written via a
    // tmp file and renamed, so a reader always sees complete content). A
    // helper started from outside, visible through the lock file, counts too.
    let mut port = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Ok(text) = fs::read_to_string(&handshake).await
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && let Some(found) = value.get("port").and_then(Value::as_u64)
            && found > 0
            && found <= u64::from(u16::MAX)
        {
            port = Some(found as u16);
            break;
        }
        if let Some(found) = read_lock_port().await
            && probe(found).await.is_some()
        {
            port = Some(found);
            break;
        }
    }
    let Some(port) = port else {
        // Say why, with everything the helper left as a clue: whether the
        // process still lives, and what it printed on the way.
        let exited = child.try_wait().ok().flatten();
        let _ = child.kill().await;
        let mut detail = match exited {
            Some(status) => format!(", the process exited with {status}"),
            None => ", the process is alive but never wrote its port".to_string(),
        };
        let lines = stderr_lines.lock().await;
        if !lines.is_empty() {
            detail.push_str("; the helper printed: ");
            detail.push_str(&lines.join(" | "));
        }
        return Err(format!(
            "Terracotta did not report its port in time (binary: {binary:?}{detail})"
        ));
    };
    if probe(port).await.is_none() {
        let _ = child.kill().await;
        return Err(format!(
            "Terracotta wrote port {port} but its /meta does not answer on it"
        ));
    }

    *KNOWN_PORT.lock().await = Some(port);
    *OWNED_PROCESS.lock().await = Some(OwnedProcess { child, handshake });
    Ok(port)
}

/// Stops a helper this launcher started. A helper of foreign origin keeps
/// running; it belongs to whoever started it.
pub async fn stop_owned() -> Result<(), String> {
    if let Some(mut process) = OWNED_PROCESS.lock().await.take() {
        let _ = process.child.kill().await;
        let _ = fs::remove_file(&process.handshake).await;
        *KNOWN_PORT.lock().await = None;
    }
    Ok(())
}

/// The helper's current state machine position.
pub async fn state() -> Result<TerracottaState, String> {
    let port = ensure_running().await?;
    let value = get(port, "/state").await?;
    serde_json::from_value(value).map_err(|error| format!("unexpected /state shape: {error}"))
}

/// Asks the helper to host: it scans for an open LAN world, then opens a
/// room. Only works while the helper is idle; anything else answers 200 but
/// is a no-op, which the state machine shows soon enough.
pub async fn host(player: Option<String>) -> Result<(), String> {
    let port = ensure_running().await?;
    let mut path = "/state/scanning?".to_string();
    if let Some(player) = player.as_deref()
        && !player.is_empty()
    {
        path.push_str(&format!("player={}", urlencoding_lite(player)));
    }
    let _ = get(port, &path).await?;
    Ok(())
}

/// Joins a room by its invite code.
pub async fn join(room: &str, player: Option<String>) -> Result<(), String> {
    let port = ensure_running().await?;
    let code = room.trim().to_string();
    if code.is_empty() {
        return Err("the room code is empty".to_string());
    }
    let mut path = format!("/state/guesting?room={}", urlencoding_lite(&code));
    if let Some(player) = player.as_deref()
        && !player.is_empty()
    {
        path.push_str(&format!("&player={}", urlencoding_lite(player)));
    }
    let _ = get(port, &path).await?;
    Ok(())
}

/// Back to idle (`/state/ide`) — "close the room" and "back".
pub async fn reset() -> Result<(), String> {
    let port = ensure_running().await?;
    let _ = get(port, "/state/ide").await?;
    Ok(())
}

/// Graceful exit of the helper, whichever process started it.
pub async fn quit() -> Result<(), String> {
    let port = ensure_running().await?;
    let _ = get(port, "/panic?peaceful=true").await?;
    *KNOWN_PORT.lock().await = None;
    if let Some(mut process) = OWNED_PROCESS.lock().await.take() {
        let _ = process.child.kill().await;
        let _ = fs::remove_file(&process.handshake).await;
    }
    Ok(())
}

/// The handful of characters Terracotta's GET parameters actually need
/// escaped; the room codes and display names are small and tame.
fn urlencoding_lite(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Where the binary is expected, for the UI to show where it went.
pub async fn binary_location() -> PathBuf {
    binary_path()
}

/// The release version the launcher pins for downloads.
pub fn pinned_version() -> &'static str {
    RELEASE_VERSION
}

/// Reads whether the helper reports `waiting` — the state that enables the
/// host and join buttons.
pub async fn is_idle() -> bool {
    matches!(state().await, Ok(entry) if entry.state == "waiting")
}

/// Kept for the plugin wrapper: the helper directory on this machine.
pub async fn helper_directory() -> PathBuf {
    helper_dir()
}

/// Whether a helper is answering right now, without touching the state.
pub async fn is_running() -> bool {
    find_running().await.is_some()
}
