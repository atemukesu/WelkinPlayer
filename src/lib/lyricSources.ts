/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

//! Lyric provider client.
//!
//! Every provider request, payload shape, matching heuristic and QQ's
//! encrypted QRC decoding lives in the Rust backend (`src-tauri/src/lyrics`).
//! This module is the typed bridge plus the per-track id memoisation that lets
//! AMLL reuse the ids NetEase/QQ already resolved.

import { invoke } from "../api";

/** Title/artist/album used to look a track up on the music platforms. */
export interface LyricQuery {
  title: string;
  artist: string;
  album?: string;
}

/** A song hit from one platform's search. */
export interface LyricMatch {
  /** Primary platform id: the NetEase song id or the QQ song mid. */
  id: string;
  /** Secondary platform id (QQ exposes both a `mid` and a numeric `id`). */
  altId?: string;
  title: string;
  artist: string;
  album: string;
}

/** Platform identifiers resolved from a title/artist lookup. */
export interface LyricIds {
  netease?: string;
  /** QQ song mid. */
  qqMid?: string;
  /** QQ numeric song id — required for word-by-word QRC. */
  qqId?: string;
}

/** A fetched lyric plus the platform id it was resolved with. */
export interface LyricFetchResult {
  content: string;
  /** Source id for provenance tagging, e.g. `ncm/186016` or `qq/97773`. */
  sourceId?: string;
}

/** A hit from the AMLL lyric database. */
export interface AmllMatch {
  /** Database filename, passed back to {@link lyricFromAmllFile}. */
  file: string;
  title: string;
  artist: string;
  album: string;
}

/** Provider ids usable for interactive searches. */
export type LyricSearchProvider = "netease" | "qq" | "amll";

/** Search NetEase and return the best matching song. */
export async function searchNetease(query: LyricQuery): Promise<LyricMatch | null> {
  return (await invoke<LyricMatch | null>("lyric_search_netease", { query })) ?? null;
}

/** Search NetEase and return every hit, for the interactive search box. */
export async function searchNeteaseAll(query: LyricQuery): Promise<LyricMatch[]> {
  return invoke<LyricMatch[]>("lyric_search_netease_all", { query });
}

/** Search QQ Music and return the best matching song. */
export async function searchQq(query: LyricQuery): Promise<LyricMatch | null> {
  return (await invoke<LyricMatch | null>("lyric_search_qq", { query })) ?? null;
}

/** Search QQ Music and return every hit, for the interactive search box. */
export async function searchQqAll(query: LyricQuery): Promise<LyricMatch[]> {
  return invoke<LyricMatch[]>("lyric_search_qq_all", { query });
}

/** Search the AMLL database by free text. */
export async function searchAmll(query: string): Promise<AmllMatch[]> {
  return invoke<AmllMatch[]>("lyric_search_amll", { query });
}

/** Fetch one AMLL entry by its database filename. */
export async function lyricFromAmllFile(filename: string): Promise<string | null> {
  return invoke<string | null>("lyric_fetch_amll_file", { filename });
}

/** Resolve a QQ song MID to its numeric song id. */
export async function resolveQqNumericId(mid: string): Promise<string | null> {
  return invoke<string | null>("lyric_qq_numeric_id", { mid });
}

/** NetEase line-level lyrics plus the optional translation track. */
export async function lyricFromNetease(id: string): Promise<string | null> {
  return invoke<string | null>("lyric_fetch_netease", { id });
}

/** QQ lyrics with the best format available: word-by-word QRC, then LRC. */
export async function lyricFromQqBest(ids: LyricIds): Promise<LyricFetchResult | null> {
  return (await invoke<LyricFetchResult | null>("lyric_fetch_qq", { ids })) ?? null;
}

/** Word-by-word TTML from the AMLL database. */
export async function lyricFromAmll(
  ids: LyricIds,
  query: LyricQuery,
): Promise<LyricFetchResult | null> {
  return (await invoke<LyricFetchResult | null>("lyric_fetch_amll", { ids, query })) ?? null;
}

/**
 * Lazily resolve (and memoize) the platform ids for one track.
 *
 * A single title/artist search per platform is shared by every provider, so
 * AMLL does not need to rely on fuzzy search: it is looked up by the ids that
 * NetEase/QQ already resolved.
 */
export class LyricResolver {
  private readonly query: LyricQuery;
  private readonly ids: LyricIds = {};
  private neteaseResolved = false;
  private qqResolved = false;

  constructor(query: LyricQuery) {
    this.query = query;
  }

  /** Known ids without triggering a lookup. */
  get cached(): LyricIds {
    return this.ids;
  }

  /** Resolve and memoize the NetEase id. */
  async netease(): Promise<LyricIds> {
    if (!this.neteaseResolved) {
      this.neteaseResolved = true;
      this.ids.netease = (await searchNetease(this.query))?.id;
    }
    return this.ids;
  }

  /** Resolve and memoize both QQ identifiers (mid + numeric id). */
  async qq(): Promise<LyricIds> {
    if (!this.qqResolved) {
      this.qqResolved = true;
      const match = await searchQq(this.query);
      this.ids.qqMid = match?.id;
      this.ids.qqId = match?.altId;
    }
    return this.ids;
  }
}
