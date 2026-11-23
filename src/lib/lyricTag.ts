/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

//! Stamp fetched lyrics with their origin.
//!
//! The tag is written using each format's native metadata syntax, so it is
//! carried into the local cache and the WebDAV sidecar without disturbing
//! playback: unknown `[key:value]` lines (LRC/QRC) and unknown `<metadata>`
//! children (TTML) are inert metadata that never becomes a displayed lyric line.
//!
//! Writing lives in Rust (alongside the provider that produced the payload);
//! reading stays here because the renderer asks for it synchronously.

import { invoke } from "../api";

/** Where a lyric came from. */
export interface LyricSourceTag {
  /** Provider id: `amll` | `qq` | `netease`. */
  source: string;
  /** Platform id used for the lookup, e.g. `ncm/186016` or `qq/97773`. */
  sourceId?: string;
  /** Fetch date (`YYYY-MM-DD`); defaults to today. */
  fetched?: string;
}

function today(): string {
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/**
 * Attach origin metadata to a fetched lyric.
 *
 * Only LRC/QRC (bracket tags) and TTML (`<amll:meta>`) are supported; any other
 * format is returned unchanged. Full-width digits are normalised at the same
 * time so stored copies are stable.
 */
export async function tagLyric(content: string, tag: LyricSourceTag): Promise<string> {
  return invoke<string>("lyric_tag", {
    content,
    source: tag.source,
    sourceId: tag.sourceId ?? null,
    fetched: tag.fetched ?? today(),
  });
}

/** Read back the origin metadata added by {@link tagLyric}, if present. */
export function readLyricSource(content: string): LyricSourceTag | null {
  const bracket = /^\[source:([^\]]*)\]/im.exec(content);
  if (bracket) {
    return {
      source: bracket[1].trim(),
      sourceId: /^\[sourceId:([^\]]*)\]/im.exec(content)?.[1]?.trim(),
      fetched: /^\[fetched:([^\]]*)\]/im.exec(content)?.[1]?.trim(),
    };
  }
  const meta = /<amll:meta\s+key="source"\s+value="([^"]*)"/i.exec(content);
  if (!meta) return null;
  return {
    source: meta[1].trim(),
    sourceId: /<amll:meta\s+key="sourceId"\s+value="([^"]*)"/i.exec(content)?.[1]?.trim(),
    fetched: /<amll:meta\s+key="fetched"\s+value="([^"]*)"/i.exec(content)?.[1]?.trim(),
  };
}
