// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! Minimal WebDAV client built on `reqwest`.
//!
//! Wraps the handful of methods Welkin needs (PROPFIND, GET, HEAD, PUT, MOVE)
//! with Basic Auth, plus a PROPFIND multistatus parser and a recursive audio
//! listing helper. Remote paths use URL semantics; every [`RemoteEntry`] also
//! carries a decoded, POSIX-style `local_path` relative to the collection root
//! so the frontend never has to deal with Windows/POSIX separator mixes.

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use quick_xml::events::{BytesEnd, BytesStart, Event};
use quick_xml::Reader;
use reqwest::{header, Client, Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::sleep;
use zeroize::Zeroizing;

use crate::core::error::AppError;

const AUDIO_EXTENSIONS: [&str; 8] = ["mp3", "flac", "m4a", "ogg", "wav", "aac", "opus", "wma"];

/// Prefix for an opaque revision backed by a WebDAV `ETag`.
pub const REVISION_ETAG_PREFIX: &str = "etag:";
/// Prefix for a content-hash revision used when the server exposes no `ETag`.
pub const REVISION_HASH_PREFIX: &str = "hash:";

/// Hash raw bytes for a content-addressed revision token.
pub fn hash_revision(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{REVISION_HASH_PREFIX}{:x}", hasher.finalize())
}

/// Extract the raw `ETag` value from a revision token, if it is one.
pub fn etag_from_revision(revision: &str) -> Option<&str> {
    revision.strip_prefix(REVISION_ETAG_PREFIX)
}

/// Maximum number of PROPFIND requests kept in flight while walking a library.
///
/// Kept deliberately small: a large library must still list reliably, and many
/// cheap NAS / reverse-proxy WebDAV servers start returning per-entry errors or
/// 429s when a walker opens eight requests at once.
const LIST_CONCURRENCY: usize = 2;

/// Extra attempts after the first failure for a transient PROPFIND error.
const LIST_RETRIES: usize = 3;

/// Base delay for the exponential backoff between PROPFIND retries.
const RETRY_BASE_DELAY: Duration = Duration::from_millis(250);

/// Characters that must be percent-encoded inside a decoded local path
/// segment. `/` is handled by splitting the path first; `%` is included so a
/// literal percent sign in a folder name is not treated as an escape.
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'?')
    .add(b'[')
    .add(b']')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// How long a connection attempt may take before giving up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a request may stall without receiving any bytes before giving up.
///
/// This is an *inactivity* timeout, not a total-transfer deadline, so a long
/// but healthy upload/download is never aborted mid-flight.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The `Depth` header for a PROPFIND request (RFC 4918 §10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// Only the resource named by the request URI.
    Zero,
    /// The resource and its immediate children.
    One,
    /// The resource and all of its descendants (servers may refuse this).
    #[allow(dead_code)] // Part of the RFC 4918 surface; not needed by the walk.
    Infinity,
}

impl Depth {
    fn as_header(self) -> &'static str {
        match self {
            Depth::Zero => "0",
            Depth::One => "1",
            Depth::Infinity => "infinity",
        }
    }
}

/// A single file or collection returned by a PROPFIND listing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEntry {
    /// Display name (falls back to the file name when the server omits it).
    pub name: String,
    /// Remote path as it appears in the `href` (percent-encoded).
    pub path: String,
    /// Decoded path relative to the collection root, using `/` separators.
    pub local_path: String,
    /// Whether the entry is a collection (directory).
    pub is_dir: bool,
    /// `getcontentlength` in bytes, when provided.
    pub size: Option<u64>,
    /// `getlastmodified` as returned by the server (RFC 1123 string).
    pub modified: Option<String>,
    /// `creationdate` as returned by the server (ISO 8601), when provided.
    /// This is the closest the protocol offers to "when it was added", so the
    /// UI uses it (falling back to `modified`) for date-added sorting.
    pub created: Option<String>,
    /// `getcontenttype`, when provided.
    pub content_type: Option<String>,
    /// Internal hint: the server did not report a usable `resourcetype`, so a
    /// non-audio entry might actually be a collection that failed its property
    /// query. Never serialized to the frontend.
    #[serde(skip)]
    pub type_unknown: bool,
}

impl RemoteEntry {
    fn from_raw(raw: RawEntry) -> Self {
        RemoteEntry {
            name: raw.name,
            path: raw.href,
            local_path: String::new(),
            is_dir: raw.is_dir,
            size: raw.size,
            modified: raw.modified,
            created: raw.created,
            content_type: raw.content_type,
            type_unknown: raw.type_unknown,
        }
    }
}

/// Result of a recursive audio listing.
#[derive(Debug, Clone, Default)]
pub struct AudioListing {
    /// Playable audio files, deduplicated and sorted by remote path.
    pub entries: Vec<RemoteEntry>,
    /// Directories that could not be enumerated after retries. When this is
    /// non-empty, `entries` is *not* a complete snapshot: a missing song may
    /// simply live under a directory that a flaky server refused to list.
    pub failed_paths: Vec<String>,
}

impl AudioListing {
    /// Whether the server enumerated every directory in the walk.
    pub fn is_complete(&self) -> bool {
        self.failed_paths.is_empty()
    }
}

#[derive(Debug, Default)]
struct RawEntry {
    href: String,
    name: String,
    is_dir: bool,
    size: Option<u64>,
    modified: Option<String>,
    created: Option<String>,
    content_type: Option<String>,
    /// A successful `propstat` reported a `resourcetype` element. An empty
    /// element means "ordinary file"; `<collection/>` means directory.
    resourcetype_known: bool,
    /// No successful `propstat` told us what this resource is.
    type_unknown: bool,
    /// HTTP status sent directly under `<response>` (outside any propstat),
    /// e.g. a whole-entry 403/429. Kept for diagnostics.
    response_status: Option<u16>,
}

/// A directory queued for the next level of the walk.
#[derive(Debug)]
struct PendingDirectory {
    /// Decoded path used for deduplication and diagnostics.
    key: String,
    /// Encoded path used for the actual PROPFIND request. Reusing the href
    /// verbatim avoids re-encoding bugs for names containing `%`, `#`, `?`, ...
    path: String,
}

/// The properties read from a single `<D:prop>` block.
///
/// Held separately until its `<D:propstat>` closes so a non-2xx status (for
/// example a `404` block listing the properties the server could not provide)
/// can be discarded instead of being merged into the entry.
#[derive(Debug, Default)]
struct PropValues {
    name: Option<String>,
    size: Option<u64>,
    modified: Option<String>,
    created: Option<String>,
    content_type: Option<String>,
    is_dir: bool,
    /// The propstat contained a `resourcetype` element, even if empty.
    resourcetype_seen: bool,
}

/// A lightweight WebDAV client bound to a single collection + credentials.
pub struct WebDavClient {
    base: Url,
    /// Percent-decoded, non-empty segments of `base.path()`, precomputed so
    /// converting each `href` never has to re-parse or re-join the base URL.
    base_segments: Vec<String>,
    username: String,
    password: Zeroizing<String>,
    http: Client,
}

// GET/HEAD/PUT/MOVE are part of the WebDAV surface but not yet called by the
// current commands; keep them available for upcoming upload/download features.
#[allow(dead_code)]
impl WebDavClient {
    /// Build a client for `base` (e.g. `https://dav.example.com/music`).
    pub fn new(base: &str, username: &str, password: &str) -> Result<Self, AppError> {
        let base = base.trim();
        if base.is_empty() {
            return Err(AppError::invalid_argument("url", "服务器地址不能为空"));
        }

        let mut normalized = base.to_string();
        if !normalized.ends_with('/') {
            normalized.push('/');
        }

        let base = Url::parse(&normalized).map_err(|error| {
            AppError::invalid_argument("url", format!("无效的服务器地址：{error}"))
        })?;
        let base_segments = decoded_segments(base.path());

        // No global request timeout: a fixed total deadline would abort a long
        // but healthy upload/download. A connect timeout plus an inactivity
        // (read) timeout bound failures without capping the transfer size.
        let http = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(IDLE_TIMEOUT)
            .build()?;

        Ok(WebDavClient {
            base,
            base_segments,
            username: username.to_string(),
            password: Zeroizing::new(password.to_string()),
            http,
        })
    }

    fn resolve(&self, path: &str) -> Result<Url, AppError> {
        resolve_under_base(&self.base, path)
    }

    fn request(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        self.http
            .request(method, url)
            .basic_auth(&self.username, Some(self.password.as_str()))
    }

    /// Issue a `PROPFIND` request and return the raw multistatus XML body.
    pub async fn propfind(&self, path: &str, depth: Depth) -> Result<String, AppError> {
        let url = self.resolve(path)?;
        let body = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
            <d:propfind xmlns:d=\"DAV:\"><d:prop>\
            <d:displayname/><d:getcontentlength/><d:getlastmodified/>\
            <d:creationdate/><d:getcontenttype/><d:resourcetype/>\
            </d:prop></d:propfind>";

        let response = self
            .request(propfind_method(), url)
            .header("Depth", depth.as_header())
            .header(header::CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(body)
            .send()
            .await?;

        Ok(self.finish(response).await?.text().await?)
    }

    /// PROPFIND with bounded retries for transient failures.
    ///
    /// A single timeout, 429 or 5xx from a reverse proxy must not turn into a
    /// silently shorter library, so transient transport/server errors are
    /// retried with exponential backoff before they are allowed to abort.
    pub async fn propfind_with_retry(&self, path: &str, depth: Depth) -> Result<String, AppError> {
        let mut attempt = 0;
        loop {
            match self.propfind(path, depth).await {
                Ok(xml) => return Ok(xml),
                Err(error) if attempt < LIST_RETRIES && is_retryable(&error) => {
                    attempt += 1;
                    let delay = RETRY_BASE_DELAY * (1u32 << (attempt - 1));
                    log::warn!(
                        "retrying WebDAV PROPFIND '{path}' after {error} \
                         (attempt {attempt}/{LIST_RETRIES}, delay {}ms)",
                        delay.as_millis()
                    );
                    sleep(delay).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// List one collection (`Depth: 1`) addressed by an already-encoded URL
    /// path, with retries.
    ///
    /// `href`s are resolved against the collection being listed, not against
    /// the library root: servers are allowed to return relative references, and
    /// resolving those against the root would collapse same-named folders from
    /// different parents into one path.
    pub async fn list_directory(&self, path: &str) -> Result<Vec<RemoteEntry>, AppError> {
        let url = self.directory_url(path)?;
        self.list_directory_url(url).await
    }

    /// List one collection addressed by a decoded local path from the UI.
    pub async fn list_local_directory(
        &self,
        local_path: &str,
    ) -> Result<Vec<RemoteEntry>, AppError> {
        let url = self.local_directory_url(local_path)?;
        self.list_directory_url(url).await
    }

    async fn list_directory_url(&self, url: Url) -> Result<Vec<RemoteEntry>, AppError> {
        let path = path_with_query(&url);
        let xml = self.propfind_with_retry(&path, Depth::One).await?;
        self.parse_multistatus_from(&xml, &url)
    }

    /// `GET` a resource; the caller decides how to consume the body.
    pub async fn get(&self, path: &str) -> Result<reqwest::Response, AppError> {
        let url = self.resolve(path)?;
        let response = self.request(Method::GET, url).send().await?;
        self.finish(response).await
    }

    /// `GET` a UTF-8 resource together with an opaque revision token.
    ///
    /// The ETag is preferred because conditional writes can use it directly;
    /// content hashing keeps conflict detection working on servers that omit it.
    pub async fn get_text_with_revision(&self, path: &str) -> Result<(String, String), AppError> {
        let response = self.get(path).await?;
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let text = response.text().await?;
        let revision = etag
            .map(|value| format!("{REVISION_ETAG_PREFIX}{value}"))
            .unwrap_or_else(|| hash_revision(text.as_bytes()));
        Ok((text, revision))
    }

    /// `HEAD` a resource.
    pub async fn head(&self, path: &str) -> Result<reqwest::Response, AppError> {
        let url = self.resolve(path)?;
        let response = self.request(Method::HEAD, url).send().await?;
        self.finish(response).await
    }

    /// Fetch at most `max_bytes` from the start of a resource using a single
    /// HTTP `Range` request.
    ///
    /// Used to read audio file headers for metadata without downloading the
    /// whole file. If a server ignores `Range` and streams the full body, the
    /// response is still only read up to the cap.
    pub async fn get_range(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>, AppError> {
        let url = self.resolve(path)?;
        let mut response = self
            .request(Method::GET, url)
            .header(
                header::RANGE,
                format!("bytes=0-{}", max_bytes.saturating_sub(1)),
            )
            .send()
            .await?;

        let status = response.status();
        if !(status.is_success() || status == StatusCode::PARTIAL_CONTENT) {
            let message = response.text().await.unwrap_or_default();
            return Err(classify_status(status, &message));
        }

        let cap = max_bytes as usize;
        let mut buffer: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            let remaining = cap - buffer.len();
            if chunk.len() >= remaining {
                buffer.extend_from_slice(&chunk[..remaining]);
                break;
            }
            buffer.extend_from_slice(&chunk);
        }
        Ok(buffer)
    }

    /// `PUT` bytes to a resource.
    pub async fn put(&self, path: &str, content_type: &str, body: Vec<u8>) -> Result<(), AppError> {
        let url = self.resolve(path)?;
        let response = self
            .request(Method::PUT, url)
            .header(header::CONTENT_TYPE, content_type.to_string())
            .body(body)
            .send()
            .await?;
        self.finish(response).await?;
        Ok(())
    }

    /// `PUT` bytes only when the resource still matches `expected_revision`.
    ///
    /// Returns `(false, None)` when the server rejects the precondition, and
    /// `(true, revision)` with a fresh revision token after a successful write.
    /// Hash-based revisions cannot be sent as `If-Match`; callers compare them
    /// immediately before writing, which is the best a server without ETags
    /// allows.
    pub async fn put_if_match(
        &self,
        path: &str,
        content_type: &str,
        body: Vec<u8>,
        expected_revision: Option<&str>,
    ) -> Result<(bool, Option<String>), AppError> {
        let url = self.resolve(path)?;
        let body_revision = hash_revision(&body);
        let mut request = self
            .request(Method::PUT, url)
            .header(header::CONTENT_TYPE, content_type.to_string());
        if let Some(etag) = expected_revision.and_then(etag_from_revision) {
            request = request.header(header::IF_MATCH, etag);
        }
        let response = request.body(body).send().await?;
        if response.status() == StatusCode::PRECONDITION_FAILED {
            return Ok((false, None));
        }
        let response = self.finish(response).await?;
        let revision = response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(|value| format!("{REVISION_ETAG_PREFIX}{value}"))
            .unwrap_or(body_revision);
        Ok((true, Some(revision)))
    }

    /// `MOVE` a resource to a new path within the same server.
    pub async fn move_to(&self, from: &str, to: &str) -> Result<(), AppError> {
        let url = self.resolve(from)?;
        let destination = self.resolve(to)?;
        let response = self
            .request(move_method(), url)
            .header("Destination", destination.as_str())
            .header("Overwrite", "T")
            .send()
            .await?;
        self.finish(response).await?;
        Ok(())
    }

    /// `DELETE` a resource.
    pub async fn delete(&self, path: &str) -> Result<(), AppError> {
        let url = self.resolve(path)?;
        let response = self.request(Method::DELETE, url).send().await?;
        self.finish(response).await?;
        Ok(())
    }

    /// Parse a PROPFIND multistatus body into normalized entries.
    ///
    /// Kept as the root-relative entry point for tests and callers that already
    /// know the response belongs to the library root. The recursive walk uses
    /// [`Self::parse_multistatus_from`] so each response is resolved against the
    /// directory that produced it.
    pub fn parse_multistatus(&self, xml: &str) -> Result<Vec<RemoteEntry>, AppError> {
        self.parse_multistatus_from(xml, &self.base)
    }

    /// Parse a multistatus produced by a PROPFIND for `request_url`.
    fn parse_multistatus_from(
        &self,
        xml: &str,
        request_url: &Url,
    ) -> Result<Vec<RemoteEntry>, AppError> {
        let raw = parse_raw(xml)?;
        let mut entries = Vec::with_capacity(raw.len());

        for entry in raw {
            // Never trust the server's `href`: resolve it once and keep only a
            // same-origin path inside the configured root, so a hostile listing
            // cannot make us send credentials to another host.
            let resolved = match self.resolve_listing_href(request_url, &entry.href) {
                Ok(url) => url,
                Err(_) => {
                    log::warn!(
                        "ignoring WebDAV entry outside the configured server: {}",
                        entry.href
                    );
                    continue;
                }
            };

            let mut normalized = RemoteEntry::from_raw(entry);
            normalized.local_path = self.local_path_for(&resolved);
            normalized.path = path_with_query(&resolved);
            if normalized.name.trim().is_empty() {
                normalized.name = normalized
                    .local_path
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
            }
            entries.push(normalized);
        }

        Ok(entries)
    }

    // A successful PROPFIND can still omit arbitrary siblings. Merge before
    // descending so a folder seen on just one pass is also walked.
    async fn scan_directory(&self, path: &str) -> Result<(Vec<RemoteEntry>, bool), AppError> {
        let mut found = std::collections::BTreeMap::new();
        let mut had_listing = false;
        for pass in 0..=LIST_RETRIES {
            let rows = match self.list_directory(path).await {
                Ok(rows) => rows,
                Err(AppError::Xml(_)) if pass < LIST_RETRIES => {
                    sleep(RETRY_BASE_DELAY).await;
                    continue;
                }
                Err(error) if had_listing => {
                    log::warn!("WebDAV could not recheck '{path}': {error}");
                    break;
                }
                Err(error) => return Err(error),
            };
            let previous = found.len();
            let mut current = HashSet::new();
            for row in rows {
                let key = row.local_path.clone();
                current.insert(key.clone());
                match found.entry(key) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(row);
                    }
                    std::collections::btree_map::Entry::Occupied(mut slot) => {
                        if row.is_dir || (!slot.get().is_dir && !row.type_unknown) {
                            slot.insert(row);
                        }
                    }
                }
            }
            if had_listing && previous == found.len() && current.len() == previous {
                return Ok((found.into_values().collect(), true));
            }
            had_listing = true;
        }
        Ok((found.into_values().collect(), false))
    }

    /// Recursively list audio files under `root`.
    ///
    /// The walk is level-by-level with a small bounded concurrency. Each
    /// directory is attempted with retries; if it still cannot be listed, its
    /// path is reported in [`AudioListing::failed_paths`] instead of being
    /// treated as an empty folder. Callers must not interpret missing entries
    /// from an incomplete listing as deletions.
    ///
    /// Duplicate files are collapsed by decoded path: the same resource can be
    /// returned twice when a server reports both the trailing-slash and plain
    /// spellings of a collection, or repeats an entry within one multistatus.
    pub async fn list_audio_files(&self, root: &str) -> Result<AudioListing, AppError> {
        // `root` is a decoded local path from the UI ("" for the whole source).
        // Encode it once here so every PROPFIND below uses URL-safe paths.
        let root_url = self.local_directory_url(root)?;
        let root_key = self.local_path_for(&root_url);
        let root_path = path_with_query(&root_url);

        let mut files: Vec<RemoteEntry> = Vec::new();
        let mut failed_paths: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(root_key.clone());
        let mut frontier = vec![PendingDirectory {
            key: root_key.clone(),
            path: root_path,
        }];

        while !frontier.is_empty() {
            // Consume this level's directories so each future owns its path.
            // Mapping a borrowed iterator to an async block would force the
            // closure to be higher-ranked over the borrow, which Rust rejects.
            let directory_batch = std::mem::take(&mut frontier);
            let listings = stream::iter(directory_batch)
                .map(|directory| async move {
                    let result = self.scan_directory(&directory.path).await;
                    (directory, result)
                })
                .buffer_unordered(LIST_CONCURRENCY)
                .collect::<Vec<_>>()
                .await;

            let mut next = Vec::new();
            let mut unresolved = Vec::new();

            for (directory, result) in listings {
                let entries = match result {
                    Ok((entries, stable)) => {
                        if !stable {
                            failed_paths.push(directory.key.clone());
                        }
                        entries
                    }
                    Err(error) => {
                        if directory.key == root_key {
                            // The root itself is unusable; there is nothing
                            // meaningful to return.
                            return Err(error);
                        }
                        log::warn!("WebDAV could not list '{}': {error}", directory.key);
                        failed_paths.push(directory.key);
                        continue;
                    }
                };

                let directory_key = directory.key.trim_matches('/');
                for entry in entries {
                    let key = entry.local_path.trim_matches('/').to_string();
                    if key == directory_key {
                        continue;
                    }

                    if entry.is_dir {
                        if seen.insert(key.clone()) {
                            next.push(PendingDirectory {
                                key,
                                path: entry.path,
                            });
                        }
                    } else if is_audio_file(&entry.name) {
                        files.push(entry);
                    } else if entry.type_unknown {
                        // Its `resourcetype` query failed, so it might be a
                        // folder we would otherwise skip along with its whole
                        // subtree. Probe it instead of dropping it silently.
                        unresolved.push(entry);
                    }
                }
            }

            if !unresolved.is_empty() {
                let probes = stream::iter(unresolved)
                    .map(|entry| async move {
                        let result = self.classify_unknown(&entry).await;
                        (entry, result)
                    })
                    .buffer_unordered(LIST_CONCURRENCY)
                    .collect::<Vec<_>>()
                    .await;

                for (entry, result) in probes {
                    let key = entry.local_path.trim_matches('/').to_string();
                    match result {
                        Ok(Some(true)) => {
                            if seen.insert(key.clone()) {
                                next.push(PendingDirectory {
                                    key,
                                    path: entry.path,
                                });
                            }
                        }
                        Ok(Some(false)) => {
                            if is_audio_file(&entry.name) {
                                files.push(entry);
                            }
                        }
                        Ok(None) => {
                            log::warn!("WebDAV entry '{key}' still has no usable properties");
                            failed_paths.push(key);
                        }
                        Err(error) => {
                            log::warn!("WebDAV could not inspect '{key}': {error}");
                            failed_paths.push(key);
                        }
                    }
                }
            }

            frontier = next;
        }

        // Sort by the decoded path (stable across percent-encoding spellings)
        // and collapse exact duplicates. This is the last line of defence
        // against a server reporting the same object twice.
        files.sort_by(|left, right| {
            left.local_path
                .cmp(&right.local_path)
                .then_with(|| left.path.cmp(&right.path))
        });
        files.dedup_by(|left, right| left.local_path == right.local_path);
        failed_paths.sort();
        failed_paths.dedup();

        Ok(AudioListing {
            entries: files,
            failed_paths,
        })
    }

    /// Decide whether an entry with no usable `resourcetype` is a collection.
    ///
    /// `None` means the server still did not tell us, so the caller must treat
    /// the entry as unresolved instead of guessing.
    async fn classify_unknown(&self, entry: &RemoteEntry) -> Result<Option<bool>, AppError> {
        let xml = self.propfind_with_retry(&entry.path, Depth::Zero).await?;
        let raw = parse_raw(&xml)?;
        Ok(raw.into_iter().next().and_then(|raw| {
            if raw.is_dir || href_is_directory(&raw.href) {
                Some(true)
            } else if raw.resourcetype_known {
                Some(false)
            } else {
                None
            }
        }))
    }

    /// URL of a collection, guaranteed to end in `/` so relative `href`s
    /// resolve inside it instead of against its parent.
    fn directory_url(&self, path: &str) -> Result<Url, AppError> {
        let mut url = self.resolve(path)?;
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(url)
    }

    /// URL of a collection addressed by a decoded local path (`A/B`, `""` for
    /// the root). Every segment is encoded before joining, so folder names
    /// containing `#`, `?`, `%` or spaces cannot be misread as URL syntax.
    fn local_directory_url(&self, local_path: &str) -> Result<Url, AppError> {
        let mut url = self.resolve_local_path(local_path)?;
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(url)
    }

    /// Resolve a decoded local path under the collection root.
    fn resolve_local_path(&self, local_path: &str) -> Result<Url, AppError> {
        let trimmed = local_path.trim().trim_matches('/');
        if trimmed.is_empty() {
            return Ok(self.base.clone());
        }

        let mut relative = String::new();
        for segment in trimmed.split('/') {
            if segment.is_empty() {
                continue;
            }
            if segment == "." || segment == ".." {
                return Err(AppError::invalid_argument("path", "路径超出了来源目录"));
            }
            if !relative.is_empty() {
                relative.push('/');
            }
            relative.push_str(&utf8_percent_encode(segment, PATH_SEGMENT_ENCODE_SET).to_string());
        }

        let resolved = self
            .base
            .join(&relative)
            .map_err(|error| AppError::invalid_argument("path", format!("无效的路径：{error}")))?;
        validate_under_base(&self.base, &resolved)?;
        Ok(resolved)
    }

    /// Resolve a server `href` against the collection that produced it, then
    /// apply the same origin/root/credential checks as every other path.
    fn resolve_listing_href(&self, directory_url: &Url, href: &str) -> Result<Url, AppError> {
        let resolved = directory_url
            .join(href.trim())
            .map_err(|error| AppError::invalid_argument("path", format!("无效的路径：{error}")))?;
        validate_under_base(&self.base, &resolved)?;
        Ok(resolved)
    }

    /// Strip the collection prefix from an already-resolved URL and
    /// percent-decode the remainder.
    fn local_path_for(&self, url: &Url) -> String {
        let full = decoded_segments(url.path());
        let prefix = &self.base_segments;

        let rest = if full.len() >= prefix.len() && full[..prefix.len()] == prefix[..] {
            &full[prefix.len()..]
        } else {
            &full[..]
        };

        rest.join("/")
    }

    async fn finish(&self, response: reqwest::Response) -> Result<reqwest::Response, AppError> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }

        let message = response.text().await.unwrap_or_default();
        Err(classify_status(status, &message))
    }
}

/// A cached, well-known WebDAV method token.
fn propfind_method() -> Method {
    static METHOD: OnceLock<Method> = OnceLock::new();
    METHOD
        .get_or_init(|| Method::from_bytes(b"PROPFIND").expect("well-known WebDAV method token"))
        .clone()
}

/// A cached `MOVE` method token.
fn move_method() -> Method {
    static METHOD: OnceLock<Method> = OnceLock::new();
    METHOD
        .get_or_init(|| Method::from_bytes(b"MOVE").expect("well-known WebDAV method token"))
        .clone()
}

/// Resolve `path` against `base`, refusing to leave the configured origin or
/// escape the collection root.
///
/// This is the guard that keeps Basic Auth from being sent to another host: an
/// absolute URL (`http://evil/…`), a protocol-relative path (`//evil/…`) or a
/// `..` traversal all resolve to a different origin or a path outside `base`,
/// and are rejected. The `path` ultimately comes from the remote server's
/// `href` and the webview, so neither is trusted.
pub(crate) fn resolve_under_base(base: &Url, path: &str) -> Result<Url, AppError> {
    let resolved = base
        .join(path.trim())
        .map_err(|error| AppError::invalid_argument("path", format!("无效的路径：{error}")))?;
    validate_under_base(base, &resolved)?;
    Ok(resolved)
}

/// Validate an already-resolved URL against the configured collection.
fn validate_under_base(base: &Url, resolved: &Url) -> Result<(), AppError> {
    let same_origin = resolved.scheme() == base.scheme()
        && resolved.host_str() == base.host_str()
        && resolved.port_or_known_default() == base.port_or_known_default();
    let inside_root = path_within_root(resolved.path(), base.path());
    let no_credentials = resolved.username().is_empty() && resolved.password().is_none();

    if !same_origin || !inside_root || !no_credentials {
        return Err(AppError::invalid_argument(
            "path",
            "解析结果超出了已配置的服务器或音乐库目录",
        ));
    }

    Ok(())
}

/// Whether a transient failure is worth retrying.
fn is_retryable(error: &AppError) -> bool {
    match error {
        AppError::Timeout | AppError::Connection(_) | AppError::Dns(_) => true,
        AppError::Http { status, .. } => {
            matches!(*status, 408 | 425 | 429) || (500..=599).contains(status)
        }
        _ => false,
    }
}

/// Whether a `DAV:href` names a collection (servers conventionally append `/`).
fn href_is_directory(href: &str) -> bool {
    let path = href
        .trim()
        .split(|character| character == '?' || character == '#')
        .next()
        .unwrap_or_default();
    path.ends_with('/')
}

/// Whether `path` is the collection root itself or a descendant of it.
///
/// A plain `starts_with` is not enough: with a root of `/webdav/` the sibling
/// `/webdav-evil/…` also starts with `/webdav`, and a root `href` without a
/// trailing slash (`/webdav`) would fail to match. Requiring a path-segment
/// boundary fixes both.
fn path_within_root(path: &str, base_path: &str) -> bool {
    let root = base_path.trim_end_matches('/');
    if root.is_empty() {
        return true;
    }

    match path.strip_prefix(root) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
}

fn classify_status(status: StatusCode, message: &str) -> AppError {
    match status.as_u16() {
        401 => AppError::Unauthorized,
        403 => AppError::Forbidden,
        404 => AppError::WebdavNotFound("远端路径不存在".to_string()),
        code => AppError::Http {
            status: code,
            message: message.chars().take(200).collect(),
        },
    }
}

/// Whether a file name has one of the supported audio extensions.
pub fn is_audio_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| AUDIO_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// The percent-decoded, non-empty path segments of a URL path.
fn decoded_segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
        .collect()
}

/// The percent-encoded path (plus query, when present) of a resolved URL.
fn path_with_query(url: &Url) -> String {
    let mut path = url.path().to_string();
    if let Some(query) = url.query() {
        path.push('?');
        path.push_str(query);
    }
    path
}

/// Parse the numeric code from a `DAV:status` value like `HTTP/1.1 200 OK`.
fn status_code(status: &str) -> Option<u16> {
    status
        .split_whitespace()
        .find_map(|token| token.parse::<u16>().ok())
}

/// Whether a `DAV:status` value like `HTTP/1.1 200 OK` denotes success.
///
/// A missing or unparseable status is treated as success: dropping properties
/// because of a malformed status line would silently lose media entries.
fn propstat_is_success(status: &str) -> bool {
    status_code(status)
        .map(|code| (200..300).contains(&code))
        .unwrap_or(true)
}

fn parse_raw(xml: &str) -> Result<Vec<RawEntry>, AppError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut entries = Vec::new();
    let mut closed_multistatus = false;
    let mut current: Option<RawEntry> = None;
    let mut pending = PropValues::default();
    let mut in_prop = false;
    let mut in_propstat = false;
    let mut propstat_ok = true;
    let mut tag = String::new();

    loop {
        match reader
            .read_event()
            .map_err(|error| AppError::Xml(error.to_string()))?
        {
            Event::Start(element) => {
                let name = local_name(&element);
                match name.as_str() {
                    "response" => {
                        current = Some(RawEntry::default());
                        pending = PropValues::default();
                        in_prop = false;
                        in_propstat = false;
                        propstat_ok = true;
                    }
                    "propstat" => {
                        in_propstat = true;
                        // Assume success until a `<status>` says otherwise; a
                        // propstat without a status must not lose its values.
                        propstat_ok = true;
                        pending = PropValues::default();
                    }
                    "prop" if in_propstat => in_prop = true,
                    "collection" if in_prop => pending.is_dir = true,
                    "resourcetype" if in_prop => pending.resourcetype_seen = true,
                    _ => {}
                }
                tag = name;
            }
            Event::Empty(element) => {
                if local_name(&element) == "multistatus" {
                    closed_multistatus = true;
                }
                if in_prop {
                    match local_name(&element).as_str() {
                        "collection" => pending.is_dir = true,
                        "resourcetype" => pending.resourcetype_seen = true,
                        _ => {}
                    }
                }
            }
            Event::Text(text) => {
                let value = text
                    .unescape()
                    .map_err(|error| AppError::Xml(error.to_string()))?
                    .into_owned();
                record_value(
                    current.as_mut(),
                    &mut pending,
                    &tag,
                    in_prop,
                    in_propstat,
                    &mut propstat_ok,
                    value,
                );
            }
            Event::CData(cdata) => {
                let value = cdata
                    .decode()
                    .map_err(|error| AppError::Xml(error.to_string()))?
                    .into_owned();
                record_value(
                    current.as_mut(),
                    &mut pending,
                    &tag,
                    in_prop,
                    in_propstat,
                    &mut propstat_ok,
                    value,
                );
            }
            Event::End(element) => {
                match end_local_name(&element).as_str() {
                    "multistatus" => closed_multistatus = true,
                    "response" => {
                        if let Some(mut entry) = current.take() {
                            // A collection is usually reported with a trailing
                            // slash even when its property query failed. Trust
                            // that hint so the walk still descends into it.
                            if href_is_directory(&entry.href) {
                                entry.is_dir = true;
                            }
                            entry.type_unknown = !entry.resourcetype_known && !entry.is_dir;
                            if entry.type_unknown {
                                match entry.response_status {
                                    Some(status) if !(200..300).contains(&status) => {
                                        log::debug!(
                                            "WebDAV response for '{}' had no usable \
                                             properties (status {status})",
                                            entry.href
                                        );
                                    }
                                    _ => log::debug!(
                                        "WebDAV response for '{}' had no usable \
                                         properties",
                                        entry.href
                                    ),
                                }
                            }
                            entries.push(entry);
                        }
                    }
                    "prop" => in_prop = false,
                    "propstat" => {
                        in_propstat = false;
                        if propstat_ok {
                            if let Some(entry) = current.as_mut() {
                                let props = std::mem::take(&mut pending);
                                entry.resourcetype_known |= props.resourcetype_seen;
                                apply_props(entry, props);
                            }
                        }
                    }
                    _ => {}
                }
                tag.clear();
            }
            Event::Eof if closed_multistatus => break,
            Event::Eof => return Err(AppError::Xml("Incomplete WebDAV multistatus".into())),
            _ => {}
        }
    }

    Ok(entries)
}

/// Route a text/CDATA value to the field named by the current element.
fn record_value(
    entry: Option<&mut RawEntry>,
    pending: &mut PropValues,
    tag: &str,
    in_prop: bool,
    in_propstat: bool,
    propstat_ok: &mut bool,
    value: String,
) {
    let Some(entry) = entry else {
        return;
    };

    if tag == "status" && in_propstat && !in_prop {
        *propstat_ok = propstat_is_success(&value);
        return;
    }

    // A whole-entry status (`<response><status>HTTP/1.1 403</status>...`)
    // means the server refused this resource instead of returning per-property
    // values. Record it so the walker knows the entry is unresolved.
    if tag == "status" && !in_propstat && !in_prop {
        entry.response_status = status_code(&value);
        return;
    }

    if !in_prop {
        // `href` is a direct child of `<response>`, not of `<prop>`.
        if tag == "href" {
            entry.href = value;
        }
        return;
    }

    match tag {
        "displayname" => pending.name = Some(value),
        "getcontentlength" => pending.size = value.trim().parse().ok(),
        "getlastmodified" => pending.modified = Some(value),
        "creationdate" => pending.created = Some(value),
        "getcontenttype" => pending.content_type = Some(value),
        _ => {}
    }
}

/// Merge the buffered properties of a successful propstat into the entry.
fn apply_props(entry: &mut RawEntry, props: PropValues) {
    if let Some(name) = props.name {
        entry.name = name;
    }
    if let Some(size) = props.size {
        entry.size = Some(size);
    }
    if let Some(modified) = props.modified {
        entry.modified = Some(modified);
    }
    if let Some(created) = props.created {
        entry.created = Some(created);
    }
    if let Some(content_type) = props.content_type {
        entry.content_type = Some(content_type);
    }
    if props.is_dir {
        entry.is_dir = true;
    }
}

fn local_name(element: &BytesStart) -> String {
    String::from_utf8_lossy(element.local_name().as_ref()).into_owned()
}

fn end_local_name(element: &BytesEnd) -> String {
    String::from_utf8_lossy(element.local_name().as_ref()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/music/</D:href>
    <D:propstat>
      <D:prop>
        <D:displayname>music</D:displayname>
        <D:resourcetype><D:collection/></D:resourcetype>
      </D:prop>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
  <D:response>
    <D:href>/music/Artist%20Name/</D:href>
    <D:propstat>
      <D:prop>
        <D:resourcetype><D:collection/></D:resourcetype>
      </D:prop>
    </D:propstat>
  </D:response>
  <D:response>
    <D:href>/music/Artist%20Name/Song.mp3</D:href>
    <D:propstat>
      <D:prop>
        <D:displayname>Song.mp3</D:displayname>
        <D:getcontentlength>4096</D:getcontentlength>
        <D:getlastmodified>Mon, 01 Jan 2024 00:00:00 GMT</D:getlastmodified>
        <D:creationdate>2023-12-31T20:00:00Z</D:creationdate>
        <D:getcontenttype>audio/mpeg</D:getcontenttype>
      </D:prop>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
</D:multistatus>"#;

    #[test]
    fn parses_multistatus_entries() {
        let client = WebDavClient::new("https://dav.example.com/music", "user", "pass").unwrap();
        let entries = client.parse_multistatus(SAMPLE).unwrap();
        assert_eq!(entries.len(), 3);

        assert_eq!(entries[0].local_path, "");
        assert!(entries[0].is_dir);

        assert_eq!(entries[1].local_path, "Artist Name");
        assert!(entries[1].is_dir);

        assert_eq!(entries[2].local_path, "Artist Name/Song.mp3");
        assert_eq!(entries[2].size, Some(4096));
        assert_eq!(
            entries[2].created.as_deref(),
            Some("2023-12-31T20:00:00Z")
        );
        assert_eq!(entries[2].content_type.as_deref(), Some("audio/mpeg"));
        assert!(!entries[2].is_dir);
    }

    #[test]
    fn detects_audio_extensions() {
        assert!(is_audio_file("a.mp3"));
        assert!(is_audio_file("A.FLAC"));
        assert!(is_audio_file("track.m4a"));
        assert!(!is_audio_file("cover.jpg"));
        assert!(!is_audio_file("noext"));
    }

    #[test]
    fn resolves_absolute_href_without_doubling_base_path() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let url = client.resolve("/webdav/%E9%AB%98.flac").unwrap();
        assert_eq!(url.as_str(), "https://host/webdav/%E9%AB%98.flac");
    }

    #[test]
    fn resolves_relative_directory_against_base() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let url = client.resolve("Artist Name").unwrap();
        assert_eq!(url.as_str(), "https://host/webdav/Artist%20Name");
    }

    #[test]
    fn refuses_paths_that_leave_the_configured_origin() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        for path in [
            "http://evil.example/x",
            "//evil.example/x",
            "https://evil.example/x",
        ] {
            assert!(client.resolve(path).is_err(), "{path} should be rejected");
        }
    }

    #[test]
    fn refuses_paths_outside_the_collection_root() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        assert!(client.resolve("../secret").is_err());
        assert!(client.resolve("%2e%2e/%2e%2e/secret").is_err());
    }

    #[test]
    fn refuses_sibling_that_only_shares_a_name_prefix() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        assert!(client.resolve("/webdav-evil/x.mp3").is_err());
    }

    #[test]
    fn accepts_collection_root_without_trailing_slash() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        assert_eq!(
            client.resolve("/webdav").unwrap().as_str(),
            "https://host/webdav"
        );
    }

    #[test]
    fn maps_root_href_without_trailing_slash_to_empty_local_path() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/webdav</D:href><D:propstat><D:prop>
            <D:resourcetype><D:collection/></D:resourcetype>
          </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].local_path, "");
        assert!(entries[0].is_dir);
    }

    #[test]
    fn ignores_properties_from_non_success_propstat() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/webdav/a.mp3</D:href>
            <D:propstat><D:prop><D:displayname>a.mp3</D:displayname></D:prop>
              <D:status>HTTP/1.1 404 Not Found</D:status></D:propstat>
            <D:propstat><D:prop><D:getcontentlength>10</D:getcontentlength></D:prop>
              <D:status>HTTP/1.1 200 OK</D:status></D:propstat>
          </D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 1);
        // The displayname lives in the 404 propstat, so it must be ignored and
        // the name must fall back to the file name.
        assert_eq!(entries[0].name, "a.mp3");
        assert_eq!(entries[0].size, Some(10));
    }

    #[test]
    fn reads_cdata_text() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/webdav/a.mp3</D:href><D:propstat><D:prop>
            <D:displayname><![CDATA[Weird <Name> & Co]]></D:displayname>
          </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus(xml).unwrap();
        assert_eq!(entries[0].name, "Weird <Name> & Co");
    }

    #[test]
    fn drops_multistatus_entries_outside_the_server() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>http://evil.example/x.mp3</D:href><D:propstat><D:prop>
            <D:displayname>x.mp3</D:displayname></D:prop></D:propstat></D:response>
          <D:response><D:href>/webdav/ok.mp3</D:href><D:propstat><D:prop>
            <D:displayname>ok.mp3</D:displayname></D:prop></D:propstat></D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "/webdav/ok.mp3");
    }

    #[test]
    fn resolves_relative_hrefs_against_the_listed_directory() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let directory = client.directory_url("Artist/Album").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>Track.flac</D:href><D:propstat><D:prop>
            <D:displayname>Track.flac</D:displayname>
            <D:resourcetype/></D:prop>
            <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus_from(xml, &directory).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].local_path, "Artist/Album/Track.flac");
    }

    #[test]
    fn trusts_a_trailing_slash_when_properties_fail() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/webdav/Album/</D:href>
            <D:propstat><D:prop><D:resourcetype/></D:prop>
              <D:status>HTTP/1.1 424 Failed Dependency</D:status></D:propstat>
          </D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_dir);
        assert!(!entries[0].type_unknown);
    }

    #[test]
    fn encodes_decoded_local_paths_without_double_encoding() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let url = client
            .local_directory_url("Artist #1/100% Hits/歌曲")
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://host/webdav/Artist%20%231/100%25%20Hits/%E6%AD%8C%E6%9B%B2/"
        );
    }

    #[test]
    fn keeps_an_encoded_directory_url_encoded() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let url = client.directory_url("/webdav/Artist%20Name").unwrap();
        assert_eq!(url.as_str(), "https://host/webdav/Artist%20Name/");
    }

    #[test]
    fn marks_entries_without_resourcetype_as_unknown() {
        let client = WebDavClient::new("https://host/webdav", "user", "pass").unwrap();
        let xml = r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">
          <D:response><D:href>/webdav/Album</D:href>
            <D:propstat><D:prop><D:displayname>Album</D:displayname></D:prop>
              <D:status>HTTP/1.1 424 Failed Dependency</D:status></D:propstat>
          </D:response>
        </D:multistatus>"#;
        let entries = client.parse_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].is_dir);
        assert!(entries[0].type_unknown);
    }
}
