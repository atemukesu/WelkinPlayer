// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! QQ QRC → TTML conversion.
//!
//! QRC carries word timings, a `[kana:…]` reading line and a separate
//! plaintext translation track. The frontend renders TTML, so this module
//! parses QRC and serializes the same TTML shape `lyric-kit` produced while the
//! conversion still lived in the webview.

use std::sync::LazyLock;

use regex::Regex;

static LINE_HEADER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(\d+),(\d+)\]").expect("valid QRC header regex"));
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(.*?)\((\d+),(\d+)\)").expect("valid QRC word regex"));
static META_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[([a-zA-Z]+):(.*?)]$").expect("valid meta tag regex"));
static KANA_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*\[kana:(.*)\]\s*$").expect("valid kana tag regex"));
static OPEN_PAREN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*[（(]").expect("valid open paren regex"));
static CLOSE_PAREN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[）)][!?,.~!！?？，。~…、:：\s]*$").expect("valid close paren regex")
});
static TRAILING_PUNCT_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[!?,.~!！?？，。~…、:：\s]*$").expect("valid trailing punctuation regex")
});
static HAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Script=Han}").expect("valid Han regex"));
static KANA_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[\p{Script=Hiragana}\p{Script=Katakana}\u{30FC}\s]+$")
        .expect("valid kana-only regex")
});
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[\s/\\_.\-—~～·•…]+$").expect("valid placeholder regex")
});
static LRC_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[(\d+):(\d+)(?:[.:](\d{1,3}))?\]").expect("valid LRC time regex")
});
static OWNED_LINE_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\[(?:source|sourceId|fetched):").expect("valid owned tag regex")
});
static OWNED_TTML_META: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<amll:meta\s+key="(?:source|sourceId|fetched)"[^>]*/>"#)
        .expect("valid owned TTML meta regex")
});

/// Watermarks/placeholders QQ puts in its translation track.
const TRANSLATION_NOISE: [&str; 2] = ["翻译作品", "著作权"];
/// Extra phrases `lyric-kit` treats as non-lyrics when pairing translations.
const DISCLAIMER_KEYWORDS: [&str; 5] = [
    "著作权",
    "版权所有",
    "未经许可",
    "大模型提供",
    "机器翻译",
];
const ALIGN_TOLERANCE_MS: i64 = 300;

#[derive(Clone, Debug, Default)]
struct Ruby {
    word: String,
    start: f64,
    end: f64,
}

#[derive(Clone, Debug, Default)]
struct Word {
    word: String,
    start: i64,
    end: i64,
    ruby: Vec<Ruby>,
}

#[derive(Clone, Debug, Default)]
struct Line {
    words: Vec<Word>,
    translated: String,
    roman: String,
    start: i64,
    end: i64,
    is_bg: bool,
    is_duet: bool,
}

fn joined_words(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| word.word.as_str())
        .collect::<String>()
        .trim()
        .to_string()
}

fn strip_parens_and_punctuation(text: &str) -> String {
    let leading = OPEN_PAREN.replace(text, "");
    let found = CLOSE_PAREN.find(&leading);
    let stripped = match found {
        Some(matched) => &leading[..matched.start()],
        None => leading.as_ref(),
    };
    stripped.trim().to_string()
}

fn is_fully_enclosed_by_parens(text: &str) -> bool {
    let trimmed = text.trim();
    if !trimmed.starts_with('(') && !trimmed.starts_with('（') {
        return false;
    }
    let mut depth = 0i32;
    let mut first_close_at_end = false;
    for (index, character) in trimmed.char_indices() {
        match character {
            '(' | '（' => depth += 1,
            ')' | '）' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
                if depth == 0 {
                    let remaining = &trimmed[index + character.len_utf8()..];
                    if TRAILING_PUNCT_ONLY.is_match(remaining) {
                        first_close_at_end = true;
                        break;
                    }
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0 && first_close_at_end
}

fn strip_parens_from_words(
    mut words: Vec<Word>,
    original_start: i64,
    original_end: i64,
) -> Option<Vec<Word>> {
    if let Some(word) = words.iter_mut().find(|word| OPEN_PAREN.is_match(&word.word)) {
        word.word = OPEN_PAREN.replace(&word.word, "").into_owned();
    }
    if let Some(word) = words
        .iter_mut()
        .rev()
        .find(|word| CLOSE_PAREN.is_match(&word.word))
    {
        word.word = CLOSE_PAREN.replace(&word.word, "").into_owned();
    }
    let mut cleaned: Vec<Word> = words.into_iter().filter(|word| !word.word.is_empty()).collect();
    if cleaned.is_empty() {
        return None;
    }
    cleaned[0].start = cleaned[0].start.min(original_start);
    let last = cleaned.len() - 1;
    cleaned[last].end = cleaned[last].end.max(original_end);
    Some(cleaned)
}

/// Detect a fully parenthesised background-vocal line and strip its parens.
fn detect_background_line(words: &mut Vec<Word>) -> bool {
    if words.is_empty() {
        return false;
    }
    let full_text = joined_words(words);
    if !is_fully_enclosed_by_parens(&full_text) {
        return false;
    }
    if strip_parens_and_punctuation(&full_text).is_empty() {
        return false;
    }
    let original_start = words[0].start;
    let original_end = words[words.len() - 1].end;
    let Some(cleaned) = strip_parens_from_words(std::mem::take(words), original_start, original_end)
    else {
        return false;
    };
    *words = cleaned;
    true
}

fn is_japanese_ruby_tail(words: &[Word], open_index: usize) -> bool {
    let before = joined_words(&words[..open_index]);
    let Some(previous) = before.chars().last() else {
        return false;
    };
    if !HAN.is_match(&previous.to_string()) {
        return false;
    }
    let ruby_text = strip_parens_and_punctuation(&joined_words(&words[open_index..]));
    !ruby_text.is_empty() && KANA_ONLY.is_match(&ruby_text)
}

/// Split a trailing `(…)` section into a separate background-vocal line.
fn split_trailing_background(line: &mut Line) -> Option<Line> {
    let words = &line.words;
    if words.is_empty() {
        return None;
    }

    if words.len() == 1 {
        let trimmed = words[0].word.trim_end();
        let close = CLOSE_PAREN.find(trimmed)?;
        let close_index = close.start();
        let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
        let close_position = chars.iter().position(|(index, _)| *index == close_index)?;
        let mut depth = 0i32;
        let mut open_index = None;
        for position in (0..=close_position).rev() {
            let character = chars[position].1;
            if character == ')' || character == '）' {
                depth += 1;
            } else if character == '(' || character == '（' {
                depth -= 1;
                if depth == 0 {
                    open_index = Some(chars[position].0);
                    break;
                }
            }
        }
        let open_index = open_index?;
        if open_index == 0 {
            return None;
        }
        let main_part = trimmed[..open_index].trim_end().to_string();
        if main_part.is_empty() {
            return None;
        }
        let bg_content = strip_parens_and_punctuation(&trimmed[open_index..]);
        if bg_content.is_empty() {
            return None;
        }
        if let Some(previous) = main_part.chars().last() {
            if HAN.is_match(&previous.to_string()) && KANA_ONLY.is_match(&bg_content) {
                return None;
            }
        }
        line.words[0].word = main_part;
        return Some(Line {
            words: vec![Word {
                word: bg_content,
                start: line.start,
                end: line.end,
                ruby: Vec::new(),
            }],
            translated: String::new(),
            roman: String::new(),
            start: line.start,
            end: line.end,
            is_bg: true,
            is_duet: line.is_duet,
        });
    }

    let last_word = words.last()?;
    if !CLOSE_PAREN.is_match(&last_word.word) {
        return None;
    }

    let mut depth = 0i32;
    let mut open_index = None;
    'outer: for index in (0..words.len()).rev() {
        let word_text = &words[index].word;
        for (char_index, character) in word_text.char_indices().rev() {
            if character == ')' || character == '）' {
                depth += 1;
            } else if character == '(' || character == '（' {
                depth -= 1;
                if depth == 0 {
                    open_index = Some((index, char_index));
                    break 'outer;
                }
            }
        }
    }
    let (open_word, _) = open_index?;
    if open_word < 1 {
        return None;
    }
    if is_japanese_ruby_tail(words, open_word) {
        return None;
    }

    let bg_words = words[open_word..].to_vec();
    if strip_parens_and_punctuation(&joined_words(&bg_words)).is_empty() {
        return None;
    }
    let original_start = bg_words[0].start;
    let original_end = bg_words[bg_words.len() - 1].end;
    let cleaned = strip_parens_from_words(bg_words, original_start, original_end)?;

    let main_words: Vec<Word> = words[..open_word]
        .iter()
        .filter(|word| !word.word.is_empty())
        .cloned()
        .collect();
    if main_words.is_empty() {
        return None;
    }
    let new_end = main_words[main_words.len() - 1].end;
    line.words = main_words;
    line.end = new_end;

    Some(Line {
        words: cleaned.clone(),
        translated: String::new(),
        roman: String::new(),
        start: cleaned[0].start,
        end: cleaned[cleaned.len() - 1].end,
        is_bg: true,
        is_duet: line.is_duet,
    })
}

fn extract_kana_tag(text: &str) -> (String, String) {
    let mut tag = String::new();
    let mut kept = Vec::new();
    for line in text.split('\n') {
        if tag.is_empty() {
            if let Some(captures) = KANA_TAG.captures(line) {
                tag = captures.get(1).map(|value| value.as_str().to_string()).unwrap_or_default();
                continue;
            }
        }
        kept.push(line);
    }
    (kept.join("\n"), tag)
}

fn narrow_digits(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '０'..='９' => char::from_u32(character as u32 - 0xfee0).unwrap_or(character),
            _ => character,
        })
        .collect()
}

#[derive(Clone, Debug)]
struct KanaSpan {
    word: String,
    start: f64,
    end: f64,
}

#[derive(Clone, Debug)]
struct KanaUnit {
    count: usize,
    text: String,
    spans: Vec<KanaSpan>,
}

fn parse_kana_units(raw_tag: &str) -> Vec<KanaUnit> {
    let tag = narrow_digits(raw_tag);
    let chars: Vec<char> = tag.chars().collect();
    let mut units = Vec::new();
    let mut count = 0usize;
    let mut text = String::new();
    let mut spans: Vec<KanaSpan> = Vec::new();

    let flush = |units: &mut Vec<KanaUnit>, count: &mut usize, text: &mut String, spans: &mut Vec<KanaSpan>| {
        if *count == 0 {
            return;
        }
        units.push(KanaUnit {
            count: *count,
            text: std::mem::take(text),
            spans: std::mem::take(spans),
        });
        *count = 0;
    };

    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if ('1'..='9').contains(&character) {
            flush(&mut units, &mut count, &mut text, &mut spans);
            count = character.to_digit(10).unwrap_or(0) as usize;
            index += 1;
            continue;
        }
        if character == '(' {
            if let Some(offset) = chars[index..].iter().position(|value| *value == ')') {
                let end = index + offset;
                let payload: String = chars[index + 1..end].iter().collect();
                let mut parts = payload.splitn(2, ',');
                let start = parts.next().and_then(|value| value.trim().parse::<f64>().ok());
                let duration = parts.next().and_then(|value| value.trim().parse::<f64>().ok());
                if let (Some(start), Some(duration)) = (start, duration) {
                    if let Some(last) = text.chars().last() {
                        spans.push(KanaSpan {
                            word: last.to_string(),
                            start,
                            end: start + duration,
                        });
                    }
                }
                index = end + 1;
                continue;
            }
            text.push(character);
            index += 1;
            continue;
        }
        text.push(character);
        index += 1;
    }
    flush(&mut units, &mut count, &mut text, &mut spans);
    units
}

fn is_kana_base(character: char) -> bool {
    matches!(character,
        '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{3005}' | '\u{3006}' | '0'..='9' | '０'..='９')
}

fn is_digit(character: char) -> bool {
    matches!(character, '0'..='9' | '０'..='９')
}

fn apply_kana(lines: &mut [Line], tag: &str) {
    if tag.is_empty() {
        return;
    }
    let units = parse_kana_units(tag);
    if units.is_empty() {
        return;
    }

    let mut targets: Vec<(usize, usize, usize)> = Vec::new();
    for (line_index, line) in lines.iter().enumerate() {
        for (word_index, word) in line.words.iter().enumerate() {
            let chars: Vec<char> = word.word.chars().collect();
            let mut char_index = 0;
            while char_index < chars.len() {
                let character = chars[char_index];
                if is_digit(character) {
                    targets.push((line_index, word_index, char_index));
                    while char_index + 1 < chars.len() && is_digit(chars[char_index + 1]) {
                        char_index += 1;
                    }
                } else if is_kana_base(character) {
                    targets.push((line_index, word_index, char_index));
                }
                char_index += 1;
            }
        }
    }
    if targets.is_empty() {
        return;
    }

    let mut pointer = 0;
    for unit in units {
        if pointer >= targets.len() {
            break;
        }
        let count = unit.count.min(targets.len() - pointer);
        let group = &targets[pointer..pointer + count];
        pointer += count;
        if unit.text.is_empty() {
            continue;
        }

        if !unit.spans.is_empty() {
            let (line_index, word_index, _) = group[0];
            lines[line_index].words[word_index]
                .ruby
                .extend(unit.spans.iter().map(|span| Ruby {
                    word: span.word.clone(),
                    start: span.start,
                    end: span.end,
                }));
            continue;
        }

        if group.len() == 1 {
            let (line_index, word_index, char_index) = group[0];
            let (word_start, word_end, total) = {
                let word = &lines[line_index].words[word_index];
                (word.start, word.end, word.word.chars().count())
            };
            let (mut start, mut end) = (word_start, word_end);
            if total > 1 && end > start {
                let duration = (end - start) as f64 / total as f64;
                start = ((word_start as f64) + char_index as f64 * duration).round() as i64;
                end = ((start as f64) + duration).round() as i64;
            }
            lines[line_index].words[word_index].ruby.push(Ruby {
                word: unit.text.clone(),
                start: start as f64,
                end: end as f64,
            });
            continue;
        }

        let (first_line, first_word, _) = group[0];
        let (last_line, last_word, _) = group[group.len() - 1];
        let first_start = lines[first_line].words[first_word].start;
        let last_end = lines[last_line].words[last_word].end;
        lines[first_line].words[first_word].ruby.push(Ruby {
            word: unit.text,
            start: first_start as f64,
            end: last_end.max(first_start) as f64,
        });
    }
}

fn parse_qrc_words(rest: &str) -> Vec<Word> {
    let mut words = Vec::new();
    for captures in WORD.captures_iter(rest) {
        let raw = captures.get(1).map(|value| value.as_str()).unwrap_or("");
        if raw.is_empty() {
            continue;
        }
        let start: i64 = captures
            .get(2)
            .and_then(|value| value.as_str().parse().ok())
            .unwrap_or(0);
        let duration: i64 = captures
            .get(3)
            .and_then(|value| value.as_str().parse().ok())
            .unwrap_or(0);
        words.push(Word {
            word: raw.to_string(),
            start,
            end: start + duration,
            ruby: Vec::new(),
        });
    }
    words
}

fn parse_lrc_time(text: &str) -> Option<(i64, usize)> {
    let captures = LRC_TIME.captures(text)?;
    let minutes: i64 = captures.get(1)?.as_str().parse().ok()?;
    let seconds: i64 = captures.get(2)?.as_str().parse().ok()?;
    let fraction = captures.get(3).map(|value| value.as_str()).unwrap_or("");
    let millis = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<i64>().ok()? * 100,
        2 => fraction.parse::<i64>().ok()? * 10,
        _ => fraction.parse::<i64>().ok()?,
    };
    let length = captures.get(0)?.as_str().len();
    Some((minutes * 60_000 + seconds * 1_000 + millis, length))
}

fn is_meaningful_translation(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || PLACEHOLDER.is_match(trimmed) {
        return false;
    }
    DISCLAIMER_KEYWORDS
        .iter()
        .all(|keyword| !trimmed.contains(keyword))
}

/// Parse the plaintext translation track and pair it with the main lines.
fn pair_translation(lines: &mut [Line], translation_lrc: &str) {
    let mut translations: Vec<(i64, String)> = Vec::new();
    for raw in translation_lrc.split('\n') {
        let trimmed = raw.trim();
        if trimmed.is_empty() || META_TAG.is_match(trimmed) {
            continue;
        }
        let mut rest = trimmed;
        let mut times = Vec::new();
        while let Some((time, consumed)) = parse_lrc_time(rest) {
            times.push(time);
            rest = &rest[consumed..];
        }
        if times.is_empty() {
            continue;
        }
        let text = rest.trim();
        if text.is_empty()
            || text == "//"
            || TRANSLATION_NOISE.iter().any(|noise| text.contains(noise))
            || !is_meaningful_translation(text)
        {
            continue;
        }
        for time in times {
            translations.push((time, text.to_string()));
        }
    }
    translations.sort_by_key(|(time, _)| *time);

    let mut main_index = 0;
    let mut trans_index = 0;
    while main_index < lines.len() && trans_index < translations.len() {
        let difference = lines[main_index].start - translations[trans_index].0;
        if difference.abs() <= ALIGN_TOLERANCE_MS {
            lines[main_index].translated = translations[trans_index].1.clone();
            main_index += 1;
            trans_index += 1;
        } else if difference < 0 {
            main_index += 1;
        } else {
            trans_index += 1;
        }
    }
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn format_time(millis: f64) -> String {
    let total = millis.max(0.0).round() as i64;
    let millis_part = total % 1_000;
    let total_seconds = (total - millis_part) / 1_000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds - seconds) / 60;
    format!("{minutes:02}:{seconds:02}.{millis_part:03}")
}

fn word_span(word: &Word) -> String {
    if word.ruby.is_empty() {
        return format!(
            r#"<span begin="{}" end="{}">{}</span>"#,
            format_time(word.start as f64),
            format_time(word.end as f64),
            escape_xml(&word.word)
        );
    }
    let ruby = word
        .ruby
        .iter()
        .map(|ruby| {
            format!(
                r#"<span tts:ruby="text" begin="{}" end="{}">{}</span>"#,
                format_time(ruby.start),
                format_time(ruby.end),
                escape_xml(&ruby.word)
            )
        })
        .collect::<String>();
    format!(
        r#"<span tts:ruby="container"><span tts:ruby="base">{}</span><span tts:ruby="textContainer">{ruby}</span></span>"#,
        escape_xml(&word.word)
    )
}

fn word_spans(words: &[Word]) -> String {
    words.iter().map(word_span).collect::<String>()
}

fn role_span(role: &str, text: &str) -> String {
    format!(r#"      <span ttm:role="{role}">{}</span>"#, escape_xml(text))
}

fn bg_span(line: &Line) -> String {
    let mut children = vec![format!("        {}", word_spans(&line.words))];
    if !line.translated.is_empty() {
        children.push(role_span("x-translation", &line.translated));
    }
    if !line.roman.is_empty() {
        children.push(role_span("x-roman", &line.roman));
    }
    format!(
        r#"      <span ttm:role="x-bg" begin="{}" end="{}">"#,
        format_time(line.start as f64),
        format_time(line.end as f64)
    ) + "\n"
        + &children.join("\n")
        + "\n      </span>"
}

fn paragraph(main: &Line, backgrounds: &[&Line]) -> String {
    let agent = if main.is_duet {
        r#" ttm:agent="v2""#.to_string()
    } else {
        String::new()
    };
    let mut contents = vec![format!("      {}", word_spans(&main.words))];
    if !main.translated.is_empty() {
        contents.push(role_span("x-translation", &main.translated));
    }
    if !main.roman.is_empty() {
        contents.push(role_span("x-roman", &main.roman));
    }
    for background in backgrounds {
        contents.push(bg_span(background));
    }
    format!(
        r#"    <p{agent} begin="{}" end="{}">"#,
        format_time(main.start as f64),
        format_time(main.end as f64)
    ) + "\n"
        + &contents.join("\n")
        + "\n    </p>"
}

fn serialize_ttml(lines: &[Line]) -> String {
    let mut groups: Vec<(&Line, Vec<&Line>)> = Vec::new();
    for line in lines {
        if line.is_bg && !groups.is_empty() {
            groups.last_mut().expect("non-empty").1.push(line);
        } else {
            groups.push((line, Vec::new()));
        }
    }

    let current_lines = groups
        .iter()
        .map(|(main, backgrounds)| format!("      {}", paragraph(main, backgrounds)))
        .collect::<Vec<_>>();
    let div = format!("    <div>\n{}\n    </div>", current_lines.join("\n"));

    [
        r#"<?xml version="1.0" encoding="utf-8"?>"#.to_string(),
        r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xmlns:tts="http://www.w3.org/ns/ttml#styling" xmlns:amll="http://www.example.com/ns/amll">"#.to_string(),
        "  <body>".to_string(),
        div,
        "  </body>".to_string(),
        "</tt>".to_string(),
    ]
    .join("\n")
}

/// Parse QRC text and serialize it to TTML, merging an optional LRC translation.
pub fn qrc_to_ttml(qrc_text: &str, translation_lrc: Option<&str>) -> String {
    let (stripped, kana_tag) = extract_kana_tag(qrc_text);
    let mut lines: Vec<Line> = Vec::new();

    for raw in stripped.split('\n') {
        let trimmed = raw.trim();
        if trimmed.is_empty() || META_TAG.is_match(trimmed) {
            continue;
        }
        let Some(header) = LINE_HEADER.captures(trimmed) else {
            continue;
        };
        let start: i64 = header
            .get(1)
            .and_then(|value| value.as_str().parse().ok())
            .unwrap_or(0);
        let duration: i64 = header
            .get(2)
            .and_then(|value| value.as_str().parse().ok())
            .unwrap_or(0);
        let rest = &trimmed[header.get(0).expect("header matched").end()..];
        let mut words = parse_qrc_words(rest);
        if words.is_empty() {
            continue;
        }

        let is_bg = detect_background_line(&mut words);
        let mut line = Line {
            words,
            translated: String::new(),
            roman: String::new(),
            start,
            end: start + duration,
            is_bg,
            is_duet: false,
        };
        lines.push(line.clone());
        if !is_bg {
            if let Some(background) = split_trailing_background(&mut line) {
                // The split mutates the main line; replace the copy already pushed.
                let last = lines.len() - 1;
                lines[last] = line;
                lines.push(background);
            }
        }
    }

    apply_kana(&mut lines, &kana_tag);
    if let Some(translation) = translation_lrc.filter(|value| !value.trim().is_empty()) {
        pair_translation(&mut lines, translation);
    }

    serialize_ttml(&lines)
}

fn detect_format(content: &str) -> &'static str {
    let trimmed = content.trim_start();
    if trimmed.starts_with("<?xml") || trimmed.starts_with('<') {
        if trimmed.starts_with("<tt") || trimmed.contains("<tt ") {
            return "ttml";
        }
        if trimmed.contains("LyricContent=\"") || trimmed.contains("<QrcInfos") {
            return "qrc";
        }
    }
    if LINE_HEADER.is_match(trimmed) && WORD.is_match(content) {
        return "qrc";
    }
    "lrc"
}

/// Attach origin metadata to a fetched lyric (LRC/QRC bracket tags or TTML meta).
pub fn tag_lyric(
    content: &str,
    source: &str,
    source_id: Option<&str>,
    fetched: Option<&str>,
) -> String {
    let normalized = narrow_digits(content);
    let mut entries = vec![("source".to_string(), source.to_string())];
    if let Some(source_id) = source_id.filter(|value| !value.is_empty()) {
        entries.push(("sourceId".to_string(), source_id.to_string()));
    }
    if let Some(fetched) = fetched.filter(|value| !value.is_empty()) {
        entries.push(("fetched".to_string(), fetched.to_string()));
    }

    match detect_format(&normalized) {
        "ttml" => tag_ttml(&normalized, &entries),
        _ => tag_line_based(&normalized, &entries),
    }
}

fn tag_line_based(content: &str, entries: &[(String, String)]) -> String {
    let header = entries
        .iter()
        .map(|(key, value)| format!("[{key}:{value}]"))
        .collect::<Vec<_>>()
        .join("\n");
    let body = content
        .split('\n')
        .filter(|line| !OWNED_LINE_TAG.is_match(line.trim()))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{header}\n{body}")
}

fn tag_ttml(content: &str, entries: &[(String, String)]) -> String {
    let stripped = OWNED_TTML_META.replace_all(content, "");
    let block = entries
        .iter()
        .map(|(key, value)| {
            format!(
                r#"<amll:meta key="{}" value="{}"/>"#,
                escape_xml(key),
                escape_xml(value)
            )
        })
        .collect::<String>();

    if let Some(opening) = Regex::new(r"<metadata\b[^>]*>")
        .ok()
        .and_then(|regex| regex.find(&stripped).map(|matched| matched.end()))
    {
        return format!(
            "{}{}{}",
            &stripped[..opening],
            block,
            &stripped[opening..]
        );
    }
    if let Some(opening) = Regex::new(r"<head\b[^>]*>")
        .ok()
        .and_then(|regex| regex.find(&stripped).map(|matched| matched.end()))
    {
        return format!(
            "{}<metadata xmlns=\"\">{block}</metadata>{}",
            &stripped[..opening],
            &stripped[opening..]
        );
    }
    if let Some(opening) = Regex::new(r"<tt\b[^>]*>")
        .ok()
        .and_then(|regex| regex.find(&stripped).map(|matched| matched.end()))
    {
        return format!(
            "{}<head><metadata xmlns=\"\">{block}</metadata></head>{}",
            &stripped[..opening],
            &stripped[opening..]
        );
    }
    content.to_string()
}

#[cfg(test)]
mod tests {
    use super::{qrc_to_ttml, tag_lyric};

    #[test]
    fn converts_words_kana_background_and_translation() {
        let qrc = "[1000,2000]今日(1000,2000)\n\
                   [4000,1000](背(4000,400)景(4400,400))(4800,200)\n\
                   [kana:2きょう]\n";
        let translation = "[00:01.00]Today\n[00:04.00]//\n";
        let ttml = qrc_to_ttml(qrc, Some(translation));

        assert!(ttml.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"));
        assert!(ttml.contains(r#"<p begin="00:01.000" end="00:03.000">"#));
        assert!(ttml.contains(r#"<span tts:ruby="text" begin="00:01.000" end="00:03.000">きょう</span>"#));
        assert!(ttml.contains(r#"<span ttm:role="x-translation">Today</span>"#));
        assert!(ttml.contains(r#"<span ttm:role="x-bg" begin="00:04.000" end="00:05.000">"#));
        // The `//` placeholder must never surface as a translation.
        assert!(!ttml.contains("x-translation\">//"));
    }

    #[test]
    fn tags_lrc_and_ttml_without_duplicating_owned_entries() {
        let lrc = tag_lyric("[00:01.00]hi\n", "qq", Some("qq/1"), Some("2026-01-01"));
        assert_eq!(lrc, "[source:qq]\n[sourceId:qq/1]\n[fetched:2026-01-01]\n[00:01.00]hi\n");
        let retagged = tag_lyric(&lrc, "amll", None, None);
        assert_eq!(retagged, "[source:amll]\n[00:01.00]hi\n");

        let ttml = tag_lyric("<tt><body><p begin=\"00:01.000\" end=\"00:02.000\">hi</p></body></tt>", "amll", None, None);
        assert!(ttml.contains(r#"<amll:meta key="source" value="amll"/>"#));
        assert!(ttml.find("<head>").unwrap() < ttml.find("<body>").unwrap());
    }
}
