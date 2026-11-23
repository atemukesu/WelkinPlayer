// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! Lyric provider integration.
//!
//! NetEase, QQ Music and the AMLL TTML database are queried here rather than in
//! the webview: the platforms do not send CORS headers, and their payload
//! shaping, matching heuristics and QQ's encrypted word-by-word lyrics are
//! backend concerns. The frontend only chooses the provider order and persists
//! the result.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use reqwest::{header, Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::qrc::decrypt_qrc;
use super::ttml::qrc_to_ttml;
use crate::core::error::AppError;

/// A desktop browser UA; the music platforms reject the default agent.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

const NETEASE_REFERER: &str = "https://music.163.com/";
const QQ_REFERER: &str = "https://y.qq.com/";
const AMLL_BASE: &str = "https://api.amll.dev";

/// Hosts the lyric client is allowed to reach.
const ALLOWED_HOSTS: [&str; 3] = ["api.amll.dev", "music.163.com", "c.y.qq.com"];

static BRACKETED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\[(（【][^)\]}）】]*[)\]}）】]").expect("valid bracketed-qualifier regex")
});
static VERSION_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(feat|ft|with|remaster(?:ed)?|version|ver)\b\.?")
        .expect("valid version-word regex")
});
static NON_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[^\p{L}\p{N}]+").expect("valid non-word regex")
});
static VERSION_MARKERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(live|concert|remix|cover|karaoke|instrumental|acoustic|demo|伴奏|翻唱|现场|纯音乐|dj)")
        .expect("valid version-marker regex")
});
static CDATA_CONTENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<content\b[^>]*><!\[CDATA\[(.*?)\]\]></content>")
        .expect("valid content CDATA regex")
});
static CDATA_TRANSLATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<contentts\b[^>]*><!\[CDATA\[(.*?)\]\]></contentts>")
        .expect("valid translation CDATA regex")
});

/// Title/artist/album used to look a track up on the music platforms.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricQuery {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: Option<String>,
}

/// A song hit from one platform's search.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricMatch {
    /// Primary platform id: the NetEase song id or the QQ song mid.
    pub id: String,
    /// Secondary platform id (QQ exposes both a `mid` and a numeric `id`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
}

/// A hit from the AMLL lyric database.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AmllMatch {
    /// Database filename; pass this to [`lyric_from_amll_file`].
    pub file: String,
    pub title: String,
    pub artist: String,
    pub album: String,
}

/// Platform identifiers resolved from a title/artist lookup.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricIds {
    #[serde(default)]
    pub netease: Option<String>,
    /// QQ song mid.
    #[serde(default)]
    pub qq_mid: Option<String>,
    /// QQ numeric song id — required for word-by-word QRC.
    #[serde(default)]
    pub qq_id: Option<String>,
}

/// A fetched lyric plus the platform id it was resolved with.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricFetchResult {
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
}

fn http_client() -> Result<Client, AppError> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .user_agent(USER_AGENT)
        .build()?)
}

/// GET a provider URL, restricted to the known lyric hosts.
async fn tunnel(url: &str, referer: &str) -> Result<String, AppError> {
    let parsed = Url::parse(url)
        .map_err(|error| AppError::invalid_argument("url", format!("无效的歌词接口地址：{error}")))?;
    if parsed.scheme() != "https" {
        return Err(AppError::invalid_argument("url", "歌词接口必须使用 https"));
    }
    let host = parsed.host_str().unwrap_or_default();
    if !ALLOWED_HOSTS.contains(&host) {
        return Err(AppError::invalid_argument(
            "url",
            format!("不允许的歌词来源：{host}"),
        ));
    }

    log::info!("lyric http GET {}", parsed.as_str());
    let http = http_client()?;
    let response = http
        .get(parsed)
        .header(header::REFERER, referer)
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        let bytes = response.bytes().await.unwrap_or_default();
        let body = String::from_utf8_lossy(&bytes);
        let preview: String = body.chars().take(200).collect();
        log::warn!("lyric http {status}: {preview}");
        return Err(AppError::other(format!("歌词接口返回 {status}")));
    }

    // Decode as UTF-8 explicitly: QQ answers without a charset and the payloads
    // are UTF-8, so legacy guessing would turn CJK text into mojibake.
    let bytes = response.bytes().await?;
    let body = String::from_utf8_lossy(&bytes).into_owned();
    log::info!("lyric http {status} -> {} chars", body.chars().count());
    Ok(body)
}

fn decode_entities(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(semicolon) = rest.find(';') else {
            output.push_str(rest);
            return output;
        };
        let entity = &rest[1..semicolon];
        let replacement = match entity {
            "apos" => Some('\''),
            "quot" => Some('"'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "nbsp" => Some(' '),
            "amp" => Some('&'),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|value| u32::from_str_radix(value, 16).ok())
                    .or_else(|| {
                        entity
                            .strip_prefix('#')
                            .and_then(|value| value.parse::<u32>().ok())
                    });
                code.and_then(char::from_u32)
            }
        };
        match replacement {
            Some(replacement) => output.push(replacement),
            None => output.push_str(&rest[..=semicolon]),
        }
        rest = &rest[semicolon + 1..];
    }
    output.push_str(rest);
    output
}

fn merge_lyrics(main: Option<&str>, translation: Option<&str>) -> Option<String> {
    let primary = decode_entities(main.unwrap_or("")).trim().to_string();
    if primary.is_empty() {
        return None;
    }
    let secondary = decode_entities(translation.unwrap_or("")).trim().to_string();
    Some(if secondary.is_empty() {
        primary
    } else {
        format!("{primary}\n{secondary}")
    })
}

fn normalize_text(value: &str) -> String {
    let lowercase = value.to_lowercase();
    let without_brackets = BRACKETED.replace_all(&lowercase, " ");
    let without_words = VERSION_WORDS.replace_all(&without_brackets, " ");
    NON_WORD.replace_all(&without_words, "").into_owned()
}

fn match_score(query: &LyricQuery, title: &str, artist: &str, album: &str) -> i32 {
    let want_title = normalize_text(&query.title);
    let got_title = normalize_text(title);
    let want_artist = normalize_text(&query.artist);
    let got_artist = normalize_text(artist);

    let mut score = 0;
    if !want_title.is_empty() && !got_title.is_empty() {
        if want_title == got_title {
            score += 6;
        } else if got_title.contains(&want_title) || want_title.contains(&got_title) {
            score += 3;
        }
    }
    if !want_artist.is_empty() && !got_artist.is_empty() {
        let artists: Vec<&str> = got_artist
            .split([',', '&', '、', '/'])
            .map(str::trim)
            .collect();
        if got_artist == want_artist || artists.contains(&want_artist.as_str()) {
            score += 4;
        } else if got_artist.contains(&want_artist) || want_artist.contains(&got_artist) {
            score += 2;
        }
    }
    let want_album = normalize_text(query.album.as_deref().unwrap_or(""));
    if !want_album.is_empty() && want_album == normalize_text(album) {
        score += 1;
    }

    if score > 0 {
        if title.trim().to_lowercase() == query.title.trim().to_lowercase() {
            score += 2;
        }
        if VERSION_MARKERS.is_match(title) {
            score -= 2;
        }
    }
    score
}

fn pick_best<'a, T, F>(query: &LyricQuery, items: &'a [T], comparable: F) -> Option<&'a T>
where
    F: Fn(&T) -> (String, String, String),
{
    let mut best: Option<&T> = None;
    let mut best_score = 0;
    for item in items {
        let (title, artist, album) = comparable(item);
        let score = match_score(query, &title, &artist, &album);
        if score > best_score {
            best = Some(item);
            best_score = score;
        }
    }
    if best_score > 0 {
        best
    } else {
        None
    }
}

fn string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn artist_names(value: Option<&Value>, key: &str) -> String {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get(key).and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// Search NetEase and return the best matching song.
pub async fn search_netease(query: &LyricQuery) -> Result<Option<LyricMatch>, AppError> {
    let matches = netease_matches(query).await?;
    let text = query_text(query);
    match pick_best(query, &matches, comparable) {
        Some(best) => {
            log::info!(
                "netease search \"{text}\": {} results, picked {} {} / {}",
                matches.len(),
                best.id,
                best.title,
                best.artist
            );
            Ok(Some(best.clone()))
        }
        None => {
            log::warn!(
                "netease search \"{text}\": {} results, no confident match",
                matches.len()
            );
            Ok(None)
        }
    }
}

/// Search NetEase and return every hit, for the interactive search box.
pub async fn search_netease_all(query: &LyricQuery) -> Result<Vec<LyricMatch>, AppError> {
    let matches = netease_matches(query).await?;
    log::info!(
        "netease search all \"{}\": {} results",
        query_text(query),
        matches.len()
    );
    Ok(matches)
}

async fn netease_matches(query: &LyricQuery) -> Result<Vec<LyricMatch>, AppError> {
    let text = query_text(query);
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "https://music.163.com/api/search/get/web?type=1&offset=0&total=true&limit=10&s={}",
        urlencoding::encode(&text)
    );
    let body = tunnel(&url, NETEASE_REFERER).await?;
    let parsed: Value = serde_json::from_str(&body)?;
    let songs = parsed
        .pointer("/result/songs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    Ok(songs
        .iter()
        .filter_map(|song| {
            let id = song.get("id").and_then(Value::as_u64)?;
            Some(LyricMatch {
                id: id.to_string(),
                alt_id: None,
                title: string_field(song, "name").unwrap_or("").to_string(),
                artist: artist_names(song.get("artists"), "name"),
                album: song
                    .pointer("/album/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            })
        })
        .collect())
}

/// Search QQ Music and return the best matching song.
///
/// The legacy `search_for_qq_cp` endpoint still returns plain results; the newer
/// `musicu.fcg` route wants a signed request and answers with an empty list.
pub async fn search_qq(query: &LyricQuery) -> Result<Option<LyricMatch>, AppError> {
    let matches = qq_matches(query).await?;
    let text = query_text(query);
    match pick_best(query, &matches, comparable) {
        Some(best) => {
            log::info!(
                "qq search \"{text}\": {} results, picked mid={} id={} {} / {}",
                matches.len(),
                best.id,
                best.alt_id.as_deref().unwrap_or("-"),
                best.title,
                best.artist
            );
            Ok(Some(best.clone()))
        }
        None => {
            log::warn!("qq search \"{text}\": {} results, no confident match", matches.len());
            Ok(None)
        }
    }
}

/// Search QQ Music and return every hit, for the interactive search box.
pub async fn search_qq_all(query: &LyricQuery) -> Result<Vec<LyricMatch>, AppError> {
    let matches = qq_matches(query).await?;
    log::info!(
        "qq search all \"{}\": {} results",
        query_text(query),
        matches.len()
    );
    Ok(matches)
}

async fn qq_matches(query: &LyricQuery) -> Result<Vec<LyricMatch>, AppError> {
    let text = query_text(query);
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "https://c.y.qq.com/soso/fcgi-bin/search_for_qq_cp?format=json&w={}&n=10&p=1",
        urlencoding::encode(&text)
    );
    let body = tunnel(&url, QQ_REFERER).await?;
    let parsed: Value = serde_json::from_str(&body)?;
    let songs = parsed
        .pointer("/data/song/list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    Ok(songs
        .iter()
        .filter_map(|song| {
            let mid = string_field(song, "songmid").filter(|value| !value.is_empty())?;
            Some(LyricMatch {
                id: mid.to_string(),
                alt_id: song
                    .get("songid")
                    .and_then(Value::as_u64)
                    .map(|id| id.to_string()),
                title: string_field(song, "songname").unwrap_or("").to_string(),
                artist: artist_names(song.get("singer"), "name"),
                album: string_field(song, "albumname").unwrap_or("").to_string(),
            })
        })
        .collect())
}

fn query_text(query: &LyricQuery) -> String {
    format!("{} {}", query.title.trim(), query.artist.trim())
        .trim()
        .to_string()
}

fn comparable(item: &LyricMatch) -> (String, String, String) {
    (item.title.clone(), item.artist.clone(), item.album.clone())
}

/// Resolve a QQ song MID to its numeric song id.
pub async fn resolve_qq_numeric_id(mid: &str) -> Result<Option<String>, AppError> {
    let url = format!(
        "https://c.y.qq.com/v8/fcg-bin/fcg_play_single_song.fcg?songmid={}&platform=yqq&format=json",
        urlencoding::encode(mid)
    );
    let body = tunnel(&url, QQ_REFERER).await?;
    let parsed: Value = serde_json::from_str(&body)?;
    let detail = match parsed.get("data") {
        Some(Value::Array(items)) => items.first(),
        Some(value) => Some(value),
        None => None,
    };
    let resolved = detail.and_then(|value| value.get("id")).and_then(|id| match id {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) if text.chars().all(|character| character.is_ascii_digit()) => {
            Some(text.clone())
        }
        _ => None,
    });
    log::info!(
        "qq numeric id for mid={mid}: {}",
        resolved.as_deref().unwrap_or("not found")
    );
    Ok(resolved)
}

/// NetEase line-level LRC plus the optional translation track.
pub async fn lyric_from_netease(id: &str) -> Result<Option<String>, AppError> {
    let url = format!(
        "https://music.163.com/api/song/lyric?id={}&lv=-1&kv=-1&tv=-1",
        urlencoding::encode(id)
    );
    let body = tunnel(&url, NETEASE_REFERER).await?;
    let parsed: Value = serde_json::from_str(&body)?;
    let main = parsed.pointer("/lrc/lyric").and_then(Value::as_str);
    let translation = parsed.pointer("/tlyric/lyric").and_then(Value::as_str);
    let merged = merge_lyrics(main, translation);
    match &merged {
        Some(content) => log::info!(
            "netease lyric {id}: {} chars{}",
            content.chars().count(),
            if translation.is_some() { " + translation" } else { "" }
        ),
        None => log::warn!("netease lyric {id}: empty"),
    }
    Ok(merged)
}

/// QQ Music line-level LRC plus the optional translation track.
pub async fn lyric_from_qq(mid: &str) -> Result<Option<String>, AppError> {
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={}&format=json&nobase64=1&g_tk=5381",
        urlencoding::encode(mid)
    );
    let body = tunnel(&url, QQ_REFERER).await?;
    let parsed: Value = serde_json::from_str(&body)?;
    let main = parsed.get("lyric").and_then(Value::as_str);
    let translation = parsed.get("trans").and_then(Value::as_str);
    let merged = merge_lyrics(main, translation);
    match &merged {
        Some(content) => log::info!(
            "qq lyric (line-level) {mid}: {} chars{}",
            content.chars().count(),
            if translation.is_some() { " + translation" } else { "" }
        ),
        None => log::warn!("qq lyric (line-level) {mid}: empty"),
    }
    Ok(merged)
}

/// QQ word-by-word lyrics (QRC), converted to TTML.
pub async fn lyric_from_qq_qrc(song_id: &str) -> Result<Option<String>, AppError> {
    let url = format!(
        "https://c.y.qq.com/qqmusic/fcgi-bin/lyric_download.fcg?version=15&miniversion=82&lrctype=4&musicid={}",
        urlencoding::encode(song_id)
    );
    let body = tunnel(&url, "https://y.qq.com/portal/player.html").await?;

    let encrypted = CDATA_CONTENT
        .captures(&body)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().trim().to_string())
        .unwrap_or_default();
    if encrypted.is_empty() {
        log::warn!("qq qrc {song_id}: response has no <content> payload");
        return Ok(None);
    }

    log::info!(
        "qq qrc {song_id}: decrypting {} hex chars",
        encrypted.chars().count()
    );
    let xml = decrypt_qrc(&encrypted)?;
    let start_marker = "LyricContent=\"";
    let Some(start) = xml.find(start_marker) else {
        log::warn!("qq qrc {song_id}: decrypted but LyricContent is missing");
        return Ok(None);
    };
    let Some(end) = xml.rfind('"') else {
        log::warn!("qq qrc {song_id}: decrypted but LyricContent is unterminated");
        return Ok(None);
    };
    if end <= start {
        log::warn!("qq qrc {song_id}: decrypted but LyricContent is empty");
        return Ok(None);
    }

    let qrc = decode_entities(&xml[start + start_marker.len()..end])
        .trim()
        .to_string();
    if qrc.is_empty() {
        log::warn!("qq qrc (word-by-word) {song_id}: empty");
        return Ok(None);
    }

    let translation = CDATA_TRANSLATION
        .captures(&body)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().trim().to_string())
        .filter(|value| !value.is_empty());
    let content = qrc_to_ttml(&qrc, translation.as_deref());
    log::info!(
        "qq qrc (word-by-word) {song_id}: {} chars{}",
        content.chars().count(),
        if translation.is_some() { " + translation" } else { "" }
    );
    Ok(Some(content))
}

/// QQ lyrics with the best format available: QRC first, then line-level LRC.
pub async fn lyric_from_qq_best(ids: &LyricIds) -> Result<Option<LyricFetchResult>, AppError> {
    if let Some(qq_id) = ids.qq_id.as_deref() {
        match lyric_from_qq_qrc(qq_id).await {
            Ok(Some(content)) => {
                return Ok(Some(LyricFetchResult {
                    content,
                    source_id: Some(format!(
                        "qq/{}",
                        ids.qq_mid.as_deref().unwrap_or(qq_id)
                    )),
                }));
            }
            Ok(None) => log::warn!("qq {qq_id}: QRC empty, falling back to line-level LRC"),
            Err(error) => log::warn!("qq {qq_id}: QRC failed, falling back to line-level LRC: {error}"),
        }
    } else {
        log::warn!("qq: numeric song id missing, cannot try word-by-word QRC");
    }

    if let Some(qq_mid) = ids.qq_mid.as_deref() {
        match lyric_from_qq(qq_mid).await {
            Ok(Some(content)) => {
                return Ok(Some(LyricFetchResult {
                    content,
                    source_id: Some(format!("qq/{qq_mid}")),
                }));
            }
            Ok(None) => {}
            Err(error) => log::warn!("qq lyric (line-level) {qq_mid} failed: {error}"),
        }
    }
    log::warn!(
        "qq: no lyrics found (mid={} id={})",
        ids.qq_mid.as_deref().unwrap_or("-"),
        ids.qq_id.as_deref().unwrap_or("-")
    );
    Ok(None)
}

async fn amll_get(param: &str) -> Option<String> {
    let url = format!("{AMLL_BASE}/v1/lyrics/get?{param}");
    match tunnel(&url, AMLL_BASE).await {
        Ok(body) => {
            let parsed: Value = serde_json::from_str(&body).ok()?;
            let lyrics = parsed
                .pointer("/data/lyrics")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            log::info!(
                "amll get {param}: {}",
                lyrics
                    .as_ref()
                    .map(|value| format!("{} chars", value.chars().count()))
                    .unwrap_or_else(|| "no entry".to_string())
            );
            lyrics
        }
        Err(error) => {
            log::warn!("amll get {param} failed: {error}");
            None
        }
    }
}

fn string_array(value: Option<&Value>, key: &str) -> Vec<String> {
    value
        .and_then(|value| value.get(key))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn amll_item_matching_id(item: &Value, ids: &LyricIds) -> Option<String> {
    if let Some(netease) = ids.netease.as_deref() {
        if string_array(Some(item), "ncmMusicIds")
            .iter()
            .any(|value| value == netease)
        {
            return Some(format!("ncm/{netease}"));
        }
    }
    let qq = string_array(Some(item), "qqMusicIds");
    if let Some(qq_mid) = ids.qq_mid.as_deref() {
        if qq.iter().any(|value| value == qq_mid) {
            return Some(format!("qq/{qq_mid}"));
        }
    }
    if let Some(qq_id) = ids.qq_id.as_deref() {
        if qq.iter().any(|value| value == qq_id) {
            return Some(format!("qq/{qq_id}"));
        }
    }
    None
}

/// Search the AMLL database by free text (title and/or artist).
pub async fn search_amll(text: &str) -> Result<Vec<AmllMatch>, AppError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "{AMLL_BASE}/v1/lyrics/search?q={}&pageSize=20",
        urlencoding::encode(text)
    );
    let body = match tunnel(&url, AMLL_BASE).await {
        Ok(body) => body,
        Err(error) => {
            log::warn!("amll search \"{text}\" failed: {error}");
            return Ok(Vec::new());
        }
    };
    let parsed: Value = serde_json::from_str(&body)?;
    let items = parsed
        .pointer("/data/items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let matches: Vec<AmllMatch> = items
        .iter()
        .filter_map(|item| {
            let file = string_field(item, "filename").filter(|value| !value.is_empty())?;
            Some(AmllMatch {
                file: file.to_string(),
                title: string_array(Some(item), "musicNames")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
                artist: string_array(Some(item), "artistNames").join(", "),
                album: string_array(Some(item), "albumNames")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            })
        })
        .collect();
    log::info!("amll search \"{text}\": {} results", matches.len());
    Ok(matches)
}

/// Fetch one AMLL entry by its database filename.
pub async fn lyric_from_amll_file(filename: &str) -> Result<Option<String>, AppError> {
    if filename.trim().is_empty() {
        return Ok(None);
    }
    Ok(amll_get(&format!("filename={}", urlencoding::encode(filename))).await)
}

async fn amll_search_by_name(
    ids: &LyricIds,
    query: &LyricQuery,
) -> Result<Option<(String, Option<String>)>, AppError> {
    if query.title.trim().is_empty() {
        return Ok(None);
    }
    let mut params = vec![format!("musicName={}", urlencoding::encode(query.title.trim()))];
    if !query.artist.trim().is_empty() {
        params.push(format!("artistName={}", urlencoding::encode(query.artist.trim())));
    }
    if let Some(album) = query.album.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        params.push(format!("albumName={}", urlencoding::encode(album)));
    }
    params.push("pageSize=10".to_string());
    let url = format!("{AMLL_BASE}/v1/lyrics/search?{}", params.join("&"));
    let body = match tunnel(&url, AMLL_BASE).await {
        Ok(body) => body,
        Err(error) => {
            log::warn!("amll search failed: {error}");
            return Ok(None);
        }
    };
    let parsed: Value = serde_json::from_str(&body)?;
    let items: Vec<&Value> = parsed
        .pointer("/data/items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("filename")
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.is_empty())
                })
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        log::warn!(
            "amll search: no entry for \"{} {}\"",
            query.title,
            query.artist
        );
        return Ok(None);
    }

    for item in &items {
        if let Some(source_id) = amll_item_matching_id(item, ids) {
            let filename = string_field(item, "filename").unwrap_or_default().to_string();
            log::info!(
                "amll search: id-verified hit {filename} ({source_id}, {} results)",
                items.len()
            );
            return Ok(Some((filename, Some(source_id))));
        }
    }

    let comparable: Vec<(&&Value, String, String, String)> = items
        .iter()
        .map(|item| {
            (
                item,
                string_array(Some(item), "musicNames")
                    .first()
                    .cloned()
                    .unwrap_or_default(),
                string_array(Some(item), "artistNames").join(", "),
                string_array(Some(item), "albumNames")
                    .first()
                    .cloned()
                    .unwrap_or_default(),
            )
        })
        .collect();
    let best = pick_best(query, &comparable, |item| {
        (item.1.clone(), item.2.clone(), item.3.clone())
    });
    match best {
        Some((item, _, _, _)) => {
            let filename = string_field(item, "filename").unwrap_or_default().to_string();
            log::warn!(
                "amll search: unverified name match {filename} ({} results, no id overlap)",
                items.len()
            );
            Ok(Some((filename, None)))
        }
        None => {
            log::warn!(
                "amll search: no name match either for \"{} {}\" ({} results)",
                query.title,
                query.artist,
                items.len()
            );
            Ok(None)
        }
    }
}

/// Word-by-word TTML from the AMLL database, looked up by platform id.
pub async fn lyric_from_amll(
    ids: &LyricIds,
    query: &LyricQuery,
) -> Result<Option<LyricFetchResult>, AppError> {
    let mut candidates: Vec<(String, String)> = Vec::new();
    if let Some(netease) = ids.netease.as_deref() {
        candidates.push((
            format!("ncmMusicId={}", urlencoding::encode(netease)),
            format!("ncm/{netease}"),
        ));
    }
    if let Some(qq_mid) = ids.qq_mid.as_deref() {
        candidates.push((
            format!("qqMusicId={}", urlencoding::encode(qq_mid)),
            format!("qq/{qq_mid}"),
        ));
    }
    if let Some(qq_id) = ids.qq_id.as_deref() {
        candidates.push((
            format!("qqMusicId={}", urlencoding::encode(qq_id)),
            format!("qq/{qq_id}"),
        ));
    }
    log::info!(
        "amll: trying platform ids {}",
        if candidates.is_empty() {
            "none resolved".to_string()
        } else {
            candidates
                .iter()
                .map(|(_, source_id)| source_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    for (param, source_id) in &candidates {
        if let Some(content) = amll_get(param).await {
            return Ok(Some(LyricFetchResult {
                content,
                source_id: Some(source_id.clone()),
            }));
        }
    }
    log::warn!("amll: no platform id hit; falling back to search");
    let Some((filename, source_id)) = amll_search_by_name(ids, query).await? else {
        return Ok(None);
    };
    let content = amll_get(&format!("filename={}", urlencoding::encode(&filename))).await;
    Ok(content.map(|content| LyricFetchResult { content, source_id }))
}
