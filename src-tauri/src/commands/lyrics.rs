// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! Lyric provider commands and persistence.
//!
//! Provider integration (search, matching, encrypted QRC decoding, TTML
//! serialization) lives in [`crate::lyrics`]. This module exposes it over Tauri
//! and keeps the cache/WebDAV sidecar write.

use tauri::AppHandle;

use super::media::{asset_hash, lyric_path, resolve_cache_dir, write_lyric};
use crate::core::error::AppError;
use crate::data::backend::backend_for;
use crate::lyrics::{
    self, AmllMatch, LyricFetchResult, LyricIds, LyricMatch, LyricQuery,
};

/// Search NetEase and return the best matching song.
#[tauri::command]
pub async fn lyric_search_netease(query: LyricQuery) -> Result<Option<LyricMatch>, AppError> {
    lyrics::search_netease(&query).await
}

/// Search NetEase and return every hit, for the interactive search box.
#[tauri::command]
pub async fn lyric_search_netease_all(query: LyricQuery) -> Result<Vec<LyricMatch>, AppError> {
    lyrics::search_netease_all(&query).await
}

/// Search QQ Music and return the best matching song.
#[tauri::command]
pub async fn lyric_search_qq(query: LyricQuery) -> Result<Option<LyricMatch>, AppError> {
    lyrics::search_qq(&query).await
}

/// Search QQ Music and return every hit, for the interactive search box.
#[tauri::command]
pub async fn lyric_search_qq_all(query: LyricQuery) -> Result<Vec<LyricMatch>, AppError> {
    lyrics::search_qq_all(&query).await
}

/// Search the AMLL database by free text.
#[tauri::command]
pub async fn lyric_search_amll(query: String) -> Result<Vec<AmllMatch>, AppError> {
    lyrics::search_amll(&query).await
}

/// Fetch one AMLL entry by its database filename.
#[tauri::command]
pub async fn lyric_fetch_amll_file(filename: String) -> Result<Option<String>, AppError> {
    lyrics::lyric_from_amll_file(&filename).await
}

/// Resolve a QQ song MID to its numeric song id (needed for word-by-word QRC).
#[tauri::command]
pub async fn lyric_qq_numeric_id(mid: String) -> Result<Option<String>, AppError> {
    lyrics::resolve_qq_numeric_id(&mid).await
}

/// Fetch NetEase line-level lyrics (with translation when available).
#[tauri::command]
pub async fn lyric_fetch_netease(id: String) -> Result<Option<String>, AppError> {
    lyrics::lyric_from_netease(&id).await
}

/// Fetch QQ lyrics, preferring word-by-word QRC over line-level LRC.
#[tauri::command]
pub async fn lyric_fetch_qq(ids: LyricIds) -> Result<Option<LyricFetchResult>, AppError> {
    lyrics::lyric_from_qq_best(&ids).await
}

/// Fetch AMLL word-by-word TTML by platform id, falling back to a name search.
#[tauri::command]
pub async fn lyric_fetch_amll(
    ids: LyricIds,
    query: LyricQuery,
) -> Result<Option<LyricFetchResult>, AppError> {
    lyrics::lyric_from_amll(&ids, &query).await
}

/// Stamp a fetched lyric with its origin (and normalise full-width digits).
#[tauri::command]
pub fn lyric_tag(
    content: String,
    source: String,
    source_id: Option<String>,
    fetched: Option<String>,
) -> String {
    lyrics::tag_lyric(
        &content,
        &source,
        source_id.as_deref(),
        fetched.as_deref(),
    )
}

/// The same-named `.lrc` sidecar path for an audio path, mirroring the Rust
/// reader/writer so the editor never re-derives the rule itself.
#[tauri::command]
pub fn lyric_sidecar_path(path: String) -> Option<String> {
    lyric_path(&path).ok()
}

/// Outcome of [`save_track_lyrics`]: the local cache always succeeds, while the
/// WebDAV sidecar upload is best-effort and reported so the UI can warn.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricSaveResult {
    /// Whether the `.lrc` sidecar was uploaded to WebDAV.
    pub uploaded: bool,
    /// Upload error message when WebDAV is configured but the write failed.
    pub upload_error: Option<String>,
}

/// Persist a fetched lyric: local cache first, then the WebDAV sidecar.
///
/// The WebDAV upload is best-effort — a missing server or a failed write must
/// never break playback, because the local cache already holds the lyrics. The
/// result reports that failure so the caller can warn instead of pretending the
/// write went through.
#[tauri::command]
pub async fn save_track_lyrics(
    app: AppHandle,
    source_id: String,
    path: String,
    content: String,
) -> Result<LyricSaveResult, AppError> {
    let dir = resolve_cache_dir(&app);
    write_lyric(&dir, &asset_hash(&source_id, &path), &content)?;
    log::info!(
        "lyrics cached for {path} ({} chars)",
        content.chars().count()
    );

    // A writable source mirrors the lyric as a same-named `.lrc` sidecar.
    let backend = match backend_for(&app, &source_id) {
        Ok(backend) => backend,
        Err(error) => {
            log::info!("source unavailable; lyrics cached locally only for {path}: {error}");
            return Ok(LyricSaveResult {
                uploaded: false,
                upload_error: None,
            });
        }
    };

    let remote = match lyric_path(&path) {
        Ok(remote) => remote,
        Err(error) => {
            return Ok(LyricSaveResult {
                uploaded: false,
                upload_error: Some(error.to_string()),
            })
        }
    };

    match backend
        .put(
            &remote,
            "text/plain; charset=utf-8",
            content.as_bytes().to_vec(),
        )
        .await
    {
        Ok(()) => {
            log::info!("lyrics sidecar written for {path}");
            Ok(LyricSaveResult {
                uploaded: true,
                upload_error: None,
            })
        }
        Err(error) => {
            log::warn!("failed to write lyrics sidecar for {path}: {error}");
            Ok(LyricSaveResult {
                uploaded: false,
                upload_error: Some(error.to_string()),
            })
        }
    }
}
