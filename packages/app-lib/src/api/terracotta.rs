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
//! - the process is started as `terracotta --hmcl <file>`; on Windows as
//!   `terracotta --hmcl2 <file>`, the in-process form the `--hmcl` stub
//!   delegates to; once the HTTP service is up, the file holds
//!   `{"port": <port>}`;
//! - an already running instance advertises itself with a two-byte big-endian
//!   port in `terracotta.lock` inside its data directory, so a second caller
//!   attaches instead of spawning a rival process;
//! - release builds send the helper's own output into
//!   `<temp>/terracotta/<timestamp>-<pid>/application.log` and print nothing
//!   on the console, so a failed start explains itself in that file;
//! - every endpoint is a GET on `http://127.0.0.1:{port}`: `/meta`, `/state`
//!   (the state machine), `/state/scanning` (host a room), `/state/guesting`
//!   (join one), `/state/ide` (back to idle) and `/panic?peaceful=true`
//!   (graceful exit).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};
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

/// The HTTP client for talking to the helper on the loopback interface. It
/// has to be its own client, not the download client: that one is https-only
/// (it fetches GitHub releases) and refuses plain `http://` URLs outright,
/// and it may route requests through a proxy — the Windows system proxy,
/// which VPN clients switch on and off — where `127.0.0.1` can never be
/// reached. Loopback traffic always goes direct, over plain HTTP.
static LOOPBACK_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .build()
        .expect("loopback client configuration should be valid")
});

/// The addresses the helper's HTTP API may answer on, tried in order. The
/// documented contract is `127.0.0.1`; `::1` is the fallback for the setups
/// that resolve `localhost` to IPv6 first.
const LOOPBACK_HOSTS: [&str; 2] = ["127.0.0.1", "[::1]"];

/// The loopback host the helper was last seen answering on, so the calls
/// below go the same way. `None` means "not probed yet", which reads as
/// `127.0.0.1`.
static KNOWN_HOST: Mutex<Option<String>> = Mutex::const_new(None);

fn http() -> &'static reqwest::Client {
    &LOOPBACK_CLIENT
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
    let host = KNOWN_HOST
        .lock()
        .await
        .clone()
        .unwrap_or_else(|| LOOPBACK_HOSTS[0].to_string());
    let url = format!("http://{host}:{port}{path}");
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

/// Whether a helper answers on this port, and which version it runs. Each
/// loopback host is tried in turn, and the one that answered is remembered
/// for the calls that follow. A `/meta` that answers without a version
/// counts as no helper; the caller's error text carries the raw details.
async fn probe(port: u16) -> Option<String> {
    for host in LOOPBACK_HOSTS {
        let url = format!("http://{host}:{port}/meta");
        let response = match http().get(&url).timeout(Duration::from_secs(3)).send().await
        {
            Ok(response) if response.status().is_success() => response,
            _ => continue,
        };
        let text = response.text().await.unwrap_or_default();
        if let Ok(meta) = serde_json::from_str::<Value>(&text)
            && let Some(version) = meta.get("version").and_then(Value::as_str)
        {
            *KNOWN_HOST.lock().await = Some(host.to_string());
            return Some(version.to_string());
        }
    }
    None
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

    // Releases come over the download client: GitHub is https and may need
    // the system proxy; the loopback client above is the opposite on
    // purpose.
    let response = DOWNLOAD_REQWEST_CLIENT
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

    // The direct form first. On Windows `--hmcl` is a stub: it starts a
    // detached copy of itself (`--hmcl2`) and exits the moment the handshake
    // file exists, which would leave the real helper outside the launcher's
    // control — kill_on_drop, stop_owned and the exit-time shutdown would all
    // hold a process that is about to be gone. `--hmcl2` is that same server,
    // run in the process we hold; unix builds only know `--hmcl`, which
    // already runs the server in-process. If the direct form is ever
    // rejected (a future release dropping the internal flag), the documented
    // `--hmcl` contract is tried once more before giving up.
    #[cfg(windows)]
    let forms: [&str; 2] = ["--hmcl2", "--hmcl"];
    #[cfg(not(windows))]
    let forms: [&str; 1] = ["--hmcl"];

    let mut last_error = "the helper could not be started".to_string();
    for form in forms {
        let _ = fs::remove_file(&handshake).await;

        let mut command = Command::new(&binary);
        command.arg(form).arg(&handshake);
        command.current_dir(&dir);
        // A helper abandoned on an error path must not outlive this function.
        command.kill_on_drop(true);
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Keep the helper's console out of the player's face
            // (CREATE_NO_WINDOW).
            command.creation_flags(0x0800_0000);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                last_error = format!("could not start {binary:?} as `terracotta {form}`: {error}");
                continue;
            }
        };

        // Whatever the helper prints while coming up is one of the clues it
        // gives when it does not come up (a missing DLL, an antivirus bite, a
        // rejected argument), so the last lines are kept for the error
        // message below. Release builds send this into the helper's own log
        // file instead, which the error reads as well.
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

        // The handshake file appears once the HTTP service is up: the port
        // is sent after Rocket lifts off, written through a tmp file and
        // renamed, so a reader always sees complete content. A helper
        // started from outside, visible through the lock file, counts too.
        let mut reported: Option<u16> = None;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Some(found) = handshake_port(&handshake).await {
                reported = Some(found);
                break;
            }
            if let Some(found) = read_lock_port().await
                && probe(found).await.is_some()
            {
                reported = Some(found);
                break;
            }
            if let Ok(Some(_)) = child.try_wait() {
                // One last look: the delegated `--hmcl` form writes the
                // handshake file and exits back to back.
                reported = handshake_port(&handshake).await;
                break;
            }
        }
        let Some(port) = reported else {
            // Say why, with everything the helper left as a clue: whether
            // the process still lives, what it printed, and what its own log
            // file says.
            let exited = child.try_wait().ok().flatten();
            let _ = child.kill().await;
            let mut detail = match exited {
                Some(status) => format!("; the process exited with {status}"),
                None => "; the process is alive but never wrote its port".to_string(),
            };
            detail.push_str(&stderr_suffix(&stderr_lines).await);
            detail.push_str(&log_suffix().await);
            last_error = format!(
                "Terracotta did not report its port in time (binary: {binary:?}, started as `terracotta {form}`{detail})"
            );
            continue;
        };

        // The port is sent only after the server actually listens, so the
        // first probe normally answers at once; the retries cover a slow
        // first launch, when an antivirus holds the fresh exe while the port
        // is already open.
        for _ in 0..12 {
            if probe(port).await.is_some() {
                *KNOWN_PORT.lock().await = Some(port);
                *OWNED_PROCESS.lock().await = Some(OwnedProcess { child, handshake });
                return Ok(port);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let exited = child.try_wait().ok().flatten();
        let _ = child.kill().await;
        let mut detail = match exited {
            Some(status) => format!("; the process exited with {status}"),
            None => String::new(),
        };
        detail.push_str(&stderr_suffix(&stderr_lines).await);
        detail.push_str(&log_suffix().await);
        last_error = format!(
            "Terracotta wrote port {port} but its /meta does not answer on it (binary: {binary:?}{detail})"
        );
    }
    Err(last_error)
}

/// The port the handshake file holds, when it holds one.
async fn handshake_port(handshake: &std::path::Path) -> Option<u16> {
    let text = fs::read_to_string(handshake).await.ok()?;
    let value = serde_json::from_str::<Value>(&text).ok()?;
    let found = value.get("port").and_then(Value::as_u64)?;
    (found > 0 && found <= u64::from(u16::MAX)).then_some(found as u16)
}

/// The lines the helper printed on stderr, as an error suffix. Empty when it
/// said nothing — release builds send this into the log file below instead.
async fn stderr_suffix(stderr_lines: &Arc<Mutex<Vec<String>>>) -> String {
    let lines = stderr_lines.lock().await;
    if lines.is_empty() {
        return String::new();
    }
    format!("; the helper printed: {}", lines.join(" | "))
}

/// The tail of the helper's own log file, as an error suffix. Terracotta
/// redirects its console into
/// `<temp>/terracotta/<timestamp>-<pid>/application.log` in release builds
/// and prints nothing itself, so this is where a failed start explains
/// itself; the freshest log of the last five minutes is the one this start
/// wrote.
async fn log_suffix() -> String {
    let Some((path, tail)) = helper_log_tail().await else {
        return String::new();
    };
    format!("; the helper's log {} says: {tail}", path.display())
}

async fn helper_log_tail() -> Option<(PathBuf, String)> {
    let root = std::env::temp_dir().join("terracotta");
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let mut dirs = fs::read_dir(&root).await.ok()?;
    while let Ok(Some(entry)) = dirs.next_entry().await {
        let log = entry.path().join("application.log");
        let Ok(meta) = fs::metadata(&log).await else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(age) = modified.elapsed() else {
            continue;
        };
        if age.as_secs() > 300 {
            continue;
        }
        if best.as_ref().is_none_or(|(time, _)| modified >= *time) {
            best = Some((modified, log));
        }
    }
    let (_, log) = best?;
    let text = fs::read_to_string(&log).await.ok()?;
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines().rev().take(8) {
        lines.push(line.chars().take(160).collect());
    }
    lines.reverse();
    let tail = lines.join(" | ");
    (!tail.is_empty()).then_some((log, tail))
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

/// The 34-character alphabet Terracotta's room codes are built from; `I` and
/// `O` are deliberately absent, read as `1` and `0` instead.
const CODE_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// The number a code body encodes, or `None` when a character is foreign to
/// Terracotta's alphabet.
fn code_value(body: &str) -> Option<u128> {
    let mut value: u128 = 0;
    for raw in body.chars() {
        let index = match raw {
            'I' => CODE_ALPHABET.iter().position(|c| *c == b'1')?,
            'O' => CODE_ALPHABET.iter().position(|c| *c == b'0')?,
            other if other.is_ascii() => CODE_ALPHABET.iter().position(|c| *c == other as u8)?,
            _ => return None,
        };
        value = value * 34 + index as u128;
    }
    Some(value)
}

/// The canonical code for a body of sixteen alphabet characters.
fn dashed_code(body: &str) -> String {
    format!(
        "U/{}-{}-{}-{}",
        &body[0..4],
        &body[4..8],
        &body[8..12],
        &body[12..]
    )
}

/// Parses one strict `U/XXXX-XXXX-XXXX-XXXX` window, the way Terracotta's
/// own parser does: dashes exactly in their slots, checksum included.
fn window_code(window: &[char]) -> Option<String> {
    if window[0] != 'U' || window[1] != '/' {
        return None;
    }
    let body: String = window[2..].iter().collect();
    let bytes = body.as_bytes();
    if bytes.len() != 19
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| (i == 4 || i == 9 || i == 14) == (*b == b'-'))
    {
        return None;
    }
    let compact: String = body.chars().filter(|c| *c != '-').collect();
    let value = code_value(&compact)?;
    (value % 7 == 0).then(|| dashed_code(&compact))
}

/// Brings a room code to the one shape Terracotta's parser accepts
/// (`U/XXXX-XXXX-XXXX-XXXX`), and the checksum (the encoded number must be a
/// multiple of 7) is verified, so a typo is reported here instead of a bare
/// HTTP 400 from the helper. A code standing inside copied text is picked
/// out the way Terracotta picks it out; a code with lost or misplaced dashes
/// is repaired, since that is what a hand-typed code usually suffers.
fn normalize_room_code(code: &str) -> Option<String> {
    let cleaned: String = code
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{FE63}' | '\u{FF0D}' => '-',
            other => other,
        })
        .collect::<String>()
        .to_ascii_uppercase();

    let chars: Vec<char> = cleaned.chars().collect();
    let window = "U/XXXX-XXXX-XXXX-XXXX".len();
    if chars.len() >= window {
        for start in 0..=chars.len() - window {
            if let Some(found) = window_code(&chars[start..start + window]) {
                return Some(found);
            }
        }
    }

    let body: String = cleaned
        .strip_prefix("U/")
        .unwrap_or(&cleaned)
        .chars()
        .filter(|c| *c != '-')
        .collect();
    if body.len() == 16 && body.bytes().all(|b| b.is_ascii_alphanumeric()) {
        let value = code_value(&body)?;
        if value % 7 == 0 {
            return Some(dashed_code(&body));
        }
    }
    None
}

/// Joins a room by its invite code.
pub async fn join(room: &str, player: Option<String>) -> Result<(), String> {
    let port = ensure_running().await?;
    let code = normalize_room_code(room).ok_or_else(|| {
        format!(
            "the room code {room:?} does not look like U/XXXX-XXXX-XXXX-XXXX — a single wrong \
             character breaks it; check it against the code the host sent"
        )
    })?;

    // A helper left in another state (an earlier attempt that never made it,
    // or a session joined from outside) answers 400 to /state/guesting;
    // bring it back to waiting first, the same way the page's "back" does.
    // A helper that is hosting right now is left alone: closing somebody's
    // room to join another is not this call's decision to make.
    let entry = get(port, "/state").await?;
    let state_name = entry
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if state_name != "waiting" {
        if state_name.starts_with("host-") {
            return Err(
                "the helper on this machine is hosting a room — close it on the LAN page before \
                 joining another"
                    .to_string(),
            );
        }
        let _ = get(port, "/state/ide").await;
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let Ok(entry) = get(port, "/state").await else {
                break;
            };
            if entry.get("state").and_then(Value::as_str) == Some("waiting") {
                break;
            }
        }
    }

    let mut path = format!("/state/guesting?room={}", urlencoding_lite(&code));
    if let Some(player) = player.as_deref()
        && !player.is_empty()
    {
        path.push_str(&format!("&player={}", urlencoding_lite(player)));
    }
    if let Err(error) = get(port, &path).await {
        if error.contains("HTTP 400") {
            return Err(format!(
                "Terracotta rejected the room code {code} (HTTP 400): double-check it with the \
                 host — a single wrong character breaks it"
            ));
        }
        return Err(error);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Rebuilds Terracotta's own `from_value`: digits are read least
    /// significant first, with the dashes pushed at 4, 8 and 12.
    fn code_of(value: u128) -> String {
        let mut code = String::from("U/");
        let mut value = value;
        for i in 0..16 {
            let v = CODE_ALPHABET[(value % 34) as usize] as char;
            value /= 34;
            if i == 4 || i == 8 || i == 12 {
                code.push('-');
            }
            code.push(v);
        }
        code
    }

    #[test]
    fn accepts_codes_terracotta_creates() {
        for value in [0u128, 7, 1234567 * 7, 34u128.pow(16) - 8] {
            let code = code_of(value);
            assert_eq!(
                normalize_room_code(&code).as_deref(),
                Some(code.as_str()),
                "the canonical code must pass"
            );
        }
    }

    #[test]
    fn repairs_sloppy_but_correct_codes() {
        let code = code_of(34u128.pow(16) - 8);
        let bare = code[2..].replace('-', "");
        // Lowercase, dashes lost, spaces sprinkled, `U/` missing.
        let sloppy = format!(" {} ", bare.to_lowercase());
        assert_eq!(normalize_room_code(&sloppy).as_deref(), Some(code.as_str()));
        // `I` and `O` are read as `1` and `0`.
        let aliased = bare.replacen('1', "I", 1).replacen('0', "O", 1);
        assert_eq!(
            normalize_room_code(&aliased).as_deref(),
            Some(code.as_str()),
            "the aliases must map back onto the canonical code"
        );
        // A code standing in copied text is picked out.
        assert_eq!(
            normalize_room_code(&format!("код: {code} заходи!")).as_deref(),
            Some(code.as_str())
        );
    }

    #[test]
    fn rejects_broken_codes() {
        // A wrong character breaks the checksum.
        let mut typo = code_of(0);
        typo.replace_range(20..21, "A");
        assert_eq!(normalize_room_code(&typo), None);
        // A wrong shape (this is the code from the bug report screenshot).
        assert_eq!(normalize_room_code("U/VMQU-HJ61T2XX-XXXX"), None);
        // Cyrillic look-alikes are foreign, not aliases.
        let mut cyrillic = code_of(7);
        cyrillic.replace_range(2..3, "А");
        assert_eq!(normalize_room_code(&cyrillic), None);
        assert_eq!(normalize_room_code(""), None);
    }
}
