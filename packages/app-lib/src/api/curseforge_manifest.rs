//! A CurseForge modpack's dependency list, read from its own zip.
//!
//! CurseForge records file relations for mods, but for a modpack the answer
//! to "what does this contain" lives only in the pack's `manifest.json`: the
//! API's file-dependency arrays come back empty for pack files, and no
//! endpoint hands the list out. Every launcher therefore reads the manifest
//! from the pack zip, and so does the dependency graph here.
//!
//! The zip is never downloaded whole. HTTP range requests walk it the way a
//! zip reader walks a local file: central directory from the archive's tail,
//! one entry out of it, that entry's bytes, inflate. A pack's manifest is a
//! few kilobytes; three small requests stand in for a fifty-megabyte
//! download. The result is cached per file id — a manifest belongs to one
//! file, which CurseForge never changes.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use flate2::read::DeflateDecoder;
use serde::Deserialize;

use crate::api::curseforge_browse::{TreeDependency, ID_PREFIX};
use crate::state::State;
use crate::util::fetch::DOWNLOAD_REQWEST_CLIENT;

/// How far behind the archive's end its central directory can hide. The
/// end-of-central-directory record is 22 bytes plus an optional comment;
/// CurseForge's packs carry no comment, and the directory itself is fetched
/// separately once the record names its size.
const ZIP_TAIL_BYTES: u64 = 65_536;

/// A pack manifest is metadata, not content: anything past this is not a
/// manifest the launcher cares about, same cap the pack installer uses.
const MANIFEST_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// No single ranged read needs more than this: the central directory of a
/// pack with thousands of override files, or the manifest entry itself.
const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;

/// Retry count for one ranged read; CDN blips are more common than failures.
const RANGE_ATTEMPTS: usize = 3;

/// How long a pack manifest's dependency list is reused. A manifest belongs
/// to one file, which never changes, so this outlives the API answer cache.
const MANIFEST_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Past this many manifests the cache is emptied rather than tracked further.
const MANIFEST_CACHE_MAX_ENTRIES: usize = 64;

static MANIFEST_CACHE: LazyLock<Mutex<HashMap<i64, (Instant, Vec<TreeDependency>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn cached_manifest(file_id: i64) -> Option<Vec<TreeDependency>> {
    let cache = MANIFEST_CACHE.lock().ok()?;
    let (at, dependencies) = cache.get(&file_id)?;
    (at.elapsed() < MANIFEST_CACHE_TTL).then(|| dependencies.clone())
}

fn remember_manifest(file_id: i64, dependencies: &[TreeDependency]) {
    if let Ok(mut cache) = MANIFEST_CACHE.lock() {
        if cache.len() >= MANIFEST_CACHE_MAX_ENTRIES {
            cache.clear();
        }
        cache.insert(file_id, (Instant::now(), dependencies.to_vec()));
    }
}

/// The manifest fields the dependency list needs. Unknown fields are ignored;
/// CurseForge has extended the format before and will again.
#[derive(Deserialize)]
struct PackManifest {
    #[serde(default)]
    files: Vec<PackManifestFile>,
}

#[derive(Deserialize)]
struct PackManifestFile {
    #[serde(rename = "projectID")]
    project_id: i64,
    #[serde(rename = "fileID")]
    file_id: i64,
    /// The format's own default: an entry without the flag is a required one.
    #[serde(default = "default_true")]
    required: bool,
}

fn default_true() -> bool {
    true
}

/// The pack's content as graph dependencies: every manifest file, the exact
/// file id the pack pins it to, required unless the manifest says otherwise.
/// `None` means the manifest was out of reach and the graph falls back to
/// what the API's file record said, which for packs is nothing.
pub(crate) async fn pack_manifest_dependencies(
    file_id: i64,
    download_url: Option<&str>,
    state: &State,
) -> Option<Vec<TreeDependency>> {
    if let Some(cached) = cached_manifest(file_id) {
        return Some(cached);
    }
    let url = download_url.filter(|url| url.starts_with("https://"))?;
    match read_pack_manifest(url, state).await {
        Ok(dependencies) => {
            remember_manifest(file_id, &dependencies);
            Some(dependencies)
        }
        Err(error) => {
            tracing::warn!(
                file_id,
                url = %url,
                %error,
                "Could not read a CurseForge pack manifest for the dependency graph"
            );
            None
        }
    }
}

async fn read_pack_manifest(url: &str, state: &State) -> crate::Result<Vec<TreeDependency>> {
    let total = probe_total_size(url, state)
        .await?
        .ok_or_else(|| input("host does not serve byte ranges"))?;

    let mut reader = RangeReader::new(url, state, total);

    // End of central directory: the archive's last record, in the tail.
    let tail_start = total.saturating_sub(ZIP_TAIL_BYTES);
    let tail = reader.read_at(tail_start, ZIP_TAIL_BYTES).await?;
    let location = end_of_central_directory(&tail, total)
        .ok_or_else(|| input("no zip end-of-central-directory record"))?;
    let (cd_offset, cd_size) = match location {
        DirectoryLocation::Standard { offset, size } => (offset, size),
        DirectoryLocation::Zip64 { record_offset } => {
            let record = reader.read_at(record_offset, 56).await?;
            if record.len() < 56 || little_endian_u32(&record, 0) != 0x0606_4b50 {
                return Err(input("bad zip64 end-of-central-directory record"));
            }
            (little_endian_u64(&record, 48), little_endian_u64(&record, 40))
        }
    };

    let directory = reader.read_at(cd_offset, cd_size.min(MAX_READ_BYTES)).await?;
    let manifest_entry = central_directory_entry(&directory, "manifest.json")
        .ok_or_else(|| input("no manifest.json in the pack zip"))?;

    // The entry's own bytes, behind a local file header whose name and extra
    // field lengths the central directory does not vouch for.
    let header = reader.read_at(manifest_entry.local_offset, 30).await?;
    if header.len() < 30 || little_endian_u32(&header, 0) != 0x0403_4b50 {
        return Err(input("bad zip local file header"));
    }
    let name_len = little_endian_u16(&header, 26) as u64;
    let extra_len = little_endian_u16(&header, 28) as u64;
    let data_offset = manifest_entry.local_offset + 30 + name_len + extra_len;
    let data = reader
        .read_at(data_offset, manifest_entry.compressed_size.max(1))
        .await?;

    let manifest_bytes = inflate(&data, manifest_entry.method, manifest_entry.uncompressed_size)?;
    let manifest: PackManifest = serde_json::from_slice(&manifest_bytes)?;

    let mut seen = HashSet::new();
    Ok(manifest
        .files
        .into_iter()
        // Packs in the wild list a file twice now and then; the graph wants
        // one edge, not two.
        .filter(|file| seen.insert(file.project_id))
        .map(|file| TreeDependency {
            project_id: format!("{ID_PREFIX}{}", file.project_id),
            version_id: Some(file.file_id.to_string()),
            dependency_type: if file.required {
                "required"
            } else {
                "optional"
            },
        })
        .collect())
}

fn input(message: impl Into<String>) -> crate::Error {
    crate::ErrorKind::InputError(message.into()).into()
}

fn little_endian_u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn little_endian_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn little_endian_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([
        bytes[at],
        bytes[at + 1],
        bytes[at + 2],
        bytes[at + 3],
        bytes[at + 4],
        bytes[at + 5],
        bytes[at + 6],
        bytes[at + 7],
    ])
}

async fn semaphore_permit(state: &State) -> crate::Result<tokio::sync::SemaphorePermit<'_>> {
    state
        .api_semaphore
        .0
        .acquire()
        .await
        .map_err(|_| input("fetch semaphore closed"))
}

/// Asks the host how large the file is: a one-byte range, answered with the
/// total in `Content-Range`. `Ok(None)` means the host does not speak ranges
/// and the manifest is out of reach.
async fn probe_total_size(url: &str, state: &State) -> crate::Result<Option<u64>> {
    let permit = semaphore_permit(state).await?;
    let response = DOWNLOAD_REQWEST_CLIENT
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
        .await;
    drop(permit);
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(url, %error, "CurseForge pack manifest range probe failed");
            return Ok(None);
        }
    };
    if response.status().as_u16() != 206 {
        return Ok(None);
    }
    let Some(total) = response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit('/').next())
        .and_then(|total| total.trim().parse::<u64>().ok())
        .filter(|total| *total > 0)
    else {
        return Ok(None);
    };
    Ok(Some(total))
}

/// One ranged GET, retried against CDN blips. The semaphore is the API one:
/// these reads are kilobytes, and the download semaphore belongs to the pack
/// installs they must not slow down.
async fn fetch_range(url: &str, start: u64, end: u64, state: &State) -> crate::Result<Bytes> {
    let mut last_error: Option<crate::Error> = None;
    for attempt in 0..RANGE_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(200 * attempt as u64)).await;
        }
        let permit = semaphore_permit(state).await?;
        let response = match DOWNLOAD_REQWEST_CLIENT
            .get(url)
            .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                drop(permit);
                last_error = Some(error.into());
                continue;
            }
        };
        if let Err(error) = response.error_for_status_ref() {
            drop(permit);
            last_error = Some(error.into());
            continue;
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                drop(permit);
                last_error = Some(error.into());
                continue;
            }
        };
        drop(permit);
        return Ok(bytes);
    }
    Err(last_error.unwrap_or_else(|| input("range request failed")))
}

/// Reads archive bytes by absolute offset. Carries the whole file in memory
/// only when a host ignores the Range header and answers with everything,
/// after which every read is a slice of what arrived.
struct RangeReader<'a> {
    url: &'a str,
    state: &'a State,
    total: u64,
    full: Option<Bytes>,
}

impl<'a> RangeReader<'a> {
    fn new(url: &'a str, state: &'a State, total: u64) -> Self {
        Self {
            url,
            state,
            total,
            full: None,
        }
    }

    async fn read_at(&mut self, offset: u64, len: u64) -> crate::Result<Bytes> {
        if let Some(full) = &self.full {
            let from = offset.min(full.len() as u64) as usize;
            let until = (offset + len).min(full.len() as u64) as usize;
            return Ok(full.slice(from..until));
        }
        if len == 0 || offset >= self.total {
            return Ok(Bytes::new());
        }
        let len = len.min(MAX_READ_BYTES);
        let end = (offset + len).min(self.total) - 1;
        let expected = (end - offset + 1) as usize;
        let body = fetch_range(self.url, offset, end, self.state).await?;
        if body.len() <= expected {
            return Ok(body);
        }
        // The server answered with the whole file instead of the window;
        // offsets into it still hold, so nothing else needs fetching.
        self.full = Some(body);
        let full = self.full.as_ref().expect("the body was just stored");
        let from = offset.min(full.len() as u64) as usize;
        let until = (offset + len).min(full.len() as u64) as usize;
        Ok(full.slice(from..until))
    }
}

/// Where the central directory hides, as the archive's tail reports it.
enum DirectoryLocation {
    /// Named by the classic end-of-central-directory record.
    Standard { offset: u64, size: u64 },
    /// Named by a zip64 end-of-central-directory record the caller fetches.
    Zip64 { record_offset: u64 },
}

/// Reads the archive's tail and locates the central directory. Zip64
/// archives are recognised through their locator, which sits directly in
/// front of the classic record and points at their own.
fn end_of_central_directory(tail: &[u8], total: u64) -> Option<DirectoryLocation> {
    const EOCD_SIG: u32 = 0x0605_4b50;
    const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;

    let mut eocd_at = None;
    for (index, window) in tail.windows(4).enumerate().rev() {
        if little_endian_u32(window, 0) == EOCD_SIG {
            eocd_at = Some(index);
            break;
        }
    }
    let eocd_at = eocd_at?;

    if eocd_at >= 20 && little_endian_u32(&tail[eocd_at - 20..], 0) == ZIP64_LOCATOR_SIG {
        // Locator: signature, the disk with the zip64 record, its offset,
        // how many disks there are.
        let record_offset = little_endian_u64(&tail[eocd_at - 20 + 8..], 0);
        if record_offset + 56 <= total {
            return Some(DirectoryLocation::Zip64 { record_offset });
        }
    }

    let cd_size = little_endian_u32(tail, eocd_at + 12) as u64;
    let cd_offset = little_endian_u32(tail, eocd_at + 16) as u64;
    if cd_offset == u32::MAX as u64 || cd_size == u32::MAX as u64 {
        // A zip64 archive whose locator was unreadable: without the record
        // there is no directory to walk.
        return None;
    }
    Some(DirectoryLocation::Standard {
        offset: cd_offset,
        size: cd_size,
    })
}

/// One central directory entry, reduced to what extracting one file needs.
struct CentralEntry {
    method: u16,
    compressed_size: u64,
    uncompressed_size: u64,
    local_offset: u64,
}

/// Walks the central directory and returns the named entry.
fn central_directory_entry(directory: &[u8], name: &str) -> Option<CentralEntry> {
    const CD_SIG: u32 = 0x0201_4b50;
    const ZIP64_EXTRA_ID: u16 = 0x0001;

    let mut position = 0;
    while position + 46 <= directory.len() {
        if little_endian_u32(directory, position) != CD_SIG {
            break;
        }
        let method = little_endian_u16(directory, position + 10);
        let compressed_size = little_endian_u32(directory, position + 20) as u64;
        let uncompressed_size = little_endian_u32(directory, position + 24) as u64;
        let name_len = little_endian_u16(directory, position + 28) as usize;
        let extra_len = little_endian_u16(directory, position + 30) as usize;
        let comment_len = little_endian_u16(directory, position + 32) as usize;
        let local_offset = little_endian_u32(directory, position + 42) as u64;

        let name_start = position + 46;
        let entry_end = name_start + name_len + extra_len + comment_len;
        if entry_end > directory.len() {
            break;
        }
        let entry_name = String::from_utf8_lossy(&directory[name_start..name_start + name_len]);

        let mut entry = CentralEntry {
            method,
            compressed_size,
            uncompressed_size,
            local_offset,
        };

        // Sizes of an archive past 4 GB live in a zip64 extra field instead.
        let needs_zip64 = compressed_size == u32::MAX as u64
            || uncompressed_size == u32::MAX as u64
            || local_offset == u32::MAX as u64;
        if needs_zip64 {
            let extra = &directory[name_start + name_len..name_start + name_len + extra_len];
            let mut extra_at = 0;
            while extra_at + 4 <= extra.len() {
                let id = little_endian_u16(extra, extra_at);
                let size = little_endian_u16(extra, extra_at + 2) as usize;
                if extra_at + 4 + size > extra.len() {
                    break;
                }
                if id == ZIP64_EXTRA_ID {
                    let payload = &extra[extra_at + 4..extra_at + 4 + size];
                    // Fields appear in the order the header masked them:
                    // uncompressed size, compressed size, local offset.
                    let mut fields = payload.chunks_exact(8).map(|chunk| {
                        little_endian_u64(chunk, 0)
                    });
                    if uncompressed_size == u32::MAX as u64
                        && let Some(value) = fields.next()
                    {
                        entry.uncompressed_size = value;
                    }
                    if compressed_size == u32::MAX as u64
                        && let Some(value) = fields.next()
                    {
                        entry.compressed_size = value;
                    }
                    if local_offset == u32::MAX as u64
                        && let Some(value) = fields.next()
                    {
                        entry.local_offset = value;
                    }
                    break;
                }
                extra_at += 4 + size;
            }
        }

        if entry_name == name {
            return Some(entry);
        }
        position = entry_end;
    }
    None
}

/// Inflates a zip entry: stored entries pass through, deflated ones go
/// through flate2. Anything else (bzip2, lzma) is out of reach for a
/// metadata read and reported as such.
fn inflate(data: &[u8], method: u16, uncompressed_size: u64) -> crate::Result<Vec<u8>> {
    if uncompressed_size > MANIFEST_MAX_BYTES {
        return Err(input("pack manifest exceeds its size limit"));
    }
    let limited = uncompressed_size.min(MANIFEST_MAX_BYTES);
    let mut out = Vec::with_capacity((limited as usize).min(4 * 1024 * 1024));
    match method {
        0 => {
            out.extend_from_slice(data);
        }
        8 => {
            DeflateDecoder::new(data)
                .take(limited + 1)
                .read_to_end(&mut out)?;
        }
        other => {
            return Err(input(format!(
                "unsupported zip compression method {other} for a pack manifest"
            )));
        }
    }
    if out.len() as u64 > MANIFEST_MAX_BYTES {
        return Err(input("pack manifest exceeds its size limit"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One little-endian field, for building test archives by hand.
    fn put_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    /// Builds the smallest archive that exercises every structure the
    /// manifest reader walks: two stored entries, a central directory and
    /// an end-of-central-directory record.
    fn stored_zip(first: &str, second: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut local_offsets = Vec::new();
        for name in [first, second] {
            local_offsets.push(out.len() as u32);
            put_u32(&mut out, 0x0403_4b50);
            put_u16(&mut out, 20); // version needed
            put_u16(&mut out, 0); // flags
            put_u16(&mut out, 0); // method: stored
            put_u16(&mut out, 0); // time
            put_u16(&mut out, 0); // date
            put_u32(&mut out, 0); // crc
            put_u32(&mut out, name.len() as u32);
            put_u32(&mut out, name.len() as u32);
            put_u16(&mut out, name.len() as u16);
            put_u16(&mut out, 0); // extra length
            out.extend_from_slice(name.as_bytes()); // the name...
            out.extend_from_slice(name.as_bytes()); // ...and the content behind it
        }
        let cd_offset = out.len() as u32;
        for (index, name) in [first, second].iter().enumerate() {
            put_u32(&mut out, 0x0201_4b50);
            put_u16(&mut out, 20); // version made by
            put_u16(&mut out, 20); // version needed
            put_u16(&mut out, 0); // flags
            put_u16(&mut out, 0); // method
            put_u16(&mut out, 0); // time
            put_u16(&mut out, 0); // date
            put_u32(&mut out, 0); // crc
            put_u32(&mut out, name.len() as u32);
            put_u32(&mut out, name.len() as u32);
            put_u16(&mut out, name.len() as u16);
            put_u16(&mut out, 0); // extra length
            put_u16(&mut out, 0); // comment length
            put_u16(&mut out, 0); // disk number
            put_u16(&mut out, 0); // internal attributes
            put_u32(&mut out, 0); // external attributes
            put_u32(&mut out, local_offsets[index]);
            out.extend_from_slice(name.as_bytes());
        }
        let cd_size = out.len() as u32 - cd_offset;
        put_u32(&mut out, 0x0605_4b50);
        put_u16(&mut out, 0); // disk number
        put_u16(&mut out, 0); // disk with the directory
        put_u16(&mut out, 2); // entries on this disk
        put_u16(&mut out, 2); // entries total
        put_u32(&mut out, cd_size);
        put_u32(&mut out, cd_offset);
        put_u16(&mut out, 0); // comment length
        out
    }

    #[test]
    fn finds_the_directory_in_the_tail() {
        let archive = stored_zip("a.txt", "manifest.json");
        let total = archive.len() as u64;
        let tail_start = total.saturating_sub(ZIP_TAIL_BYTES);
        let tail = &archive[tail_start as usize..];
        let location = end_of_central_directory(tail, total)
            .expect("the archive's tail holds its end-of-central-directory record");
        let DirectoryLocation::Standard { offset, size } = location else {
            panic!("a small archive needs no zip64 record");
        };
        let directory = &archive[offset as usize..(offset + size) as usize];
        let entry = central_directory_entry(directory, "manifest.json")
            .expect("the built archive carries manifest.json");
        assert_eq!(entry.method, 0);
        assert_eq!(entry.uncompressed_size, "manifest.json".len() as u64);
        let header_at = entry.local_offset as usize;
        assert_eq!(
            little_endian_u32(&archive[header_at..], 0),
            0x0403_4b50,
            "the entry's offset points at its local file header"
        );
        let name_len = little_endian_u16(&archive[header_at..], 26) as usize;
        let data = &archive[header_at + 30 + name_len..];
        assert_eq!(&data[..entry.compressed_size as usize], b"manifest.json");
    }

    #[test]
    fn no_directory_where_there_is_no_zip() {
        let tail = b"not an archive at all, and no signature inside";
        assert!(end_of_central_directory(tail, tail.len() as u64).is_none());
    }

    #[test]
    fn inflates_stored_and_deflated_entries() {
        assert_eq!(inflate(b"plain", 0, 5).unwrap(), b"plain");
        // "hello", deflated raw (level 9, no zlib wrapper).
        let deflated = [0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00];
        assert_eq!(inflate(&deflated, 8, 5).unwrap(), b"hello");
        assert!(inflate(b"plain", 99, 5).is_err());
        assert!(inflate(&deflated, 8, MANIFEST_MAX_BYTES + 1).is_err());
    }
}
