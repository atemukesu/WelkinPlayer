// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! Lyric provider integration, QRC decoding and TTML serialization.
//!
//! The webview only chooses the provider order and persists the result; every
//! network request, payload shape, matching heuristic and binary conversion
//! lives here.

mod provider;
mod qrc;
mod ttml;

pub use provider::{
    lyric_from_amll, lyric_from_amll_file, lyric_from_netease, lyric_from_qq_best,
    resolve_qq_numeric_id, search_amll, search_netease, search_netease_all, search_qq,
    search_qq_all, AmllMatch, LyricFetchResult, LyricIds, LyricMatch, LyricQuery,
};
pub use ttml::tag_lyric;
