<!--
  Copyright 2026 Atemukesu
  SPDX-License-Identifier: GPL-3.0-only
-->

<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Search, X } from "@lucide/vue";
import LayeredSelect from "./LayeredSelect.vue";
import { pushToast } from "../lib/toast";
import {
  lyricFromAmllFile,
  lyricFromNetease,
  lyricFromQqBest,
  searchAmll,
  searchNeteaseAll,
  searchQqAll,
  type LyricFetchResult,
  type LyricSearchProvider,
} from "../lib/lyricSources";

const props = defineProps<{
  open: boolean;
  initialQuery?: string;
  initialProvider?: LyricSearchProvider;
}>();
const emit = defineEmits<{
  close: [];
  pick: [result: LyricFetchResult & { provider: LyricSearchProvider }];
}>();
const { t } = useI18n();

const provider = ref<LyricSearchProvider>("netease");
const query = ref("");
const searching = ref(false);
const fetching = ref(false);
const results = ref<SearchHit[]>([]);
const selectedKey = ref<string | null>(null);
const input = ref<HTMLInputElement | null>(null);

interface SearchHit {
  key: string;
  title: string;
  artist: string;
  album: string;
  provider: LyricSearchProvider;
  neteaseId?: string;
  qqMid?: string;
  qqId?: string;
  file?: string;
}

const providerOptions = computed<Array<{ value: LyricSearchProvider; label: string }>>(() => [
  { value: "netease", label: t("settings.lyrics.provider.netease.short") },
  { value: "qq", label: t("settings.lyrics.provider.qq.short") },
  { value: "amll", label: t("settings.lyrics.provider.amll.short") },
]);

watch(
  () => props.open,
  async (open) => {
    if (!open) return;
    provider.value = props.initialProvider ?? "netease";
    query.value = props.initialQuery?.trim() ?? "";
    results.value = [];
    selectedKey.value = null;
    await nextTick();
    input.value?.focus();
    if (query.value) void doSearch();
  },
  { immediate: false },
);

watch(provider, () => {
  results.value = [];
  selectedKey.value = null;
});

async function doSearch() {
  const text = query.value.trim();
  if (!text || searching.value) return;
  searching.value = true;
  results.value = [];
  selectedKey.value = null;
  try {
    if (provider.value === "netease") {
      const hits = await searchNeteaseAll({ title: text, artist: "" });
      results.value = hits.map((hit) => ({
        key: `ncm/${hit.id}`,
        title: hit.title,
        artist: hit.artist,
        album: hit.album,
        provider: "netease" as const,
        neteaseId: hit.id,
      }));
    } else if (provider.value === "qq") {
      const hits = await searchQqAll({ title: text, artist: "" });
      results.value = hits.map((hit) => ({
        key: `qq/${hit.id}`,
        title: hit.title,
        artist: hit.artist,
        album: hit.album,
        provider: "qq" as const,
        qqMid: hit.id,
        qqId: hit.altId,
      }));
    } else {
      const hits = await searchAmll(text);
      results.value = hits.map((hit) => ({
        key: `amll/${hit.file}`,
        title: hit.title,
        artist: hit.artist,
        album: hit.album,
        provider: "amll" as const,
        file: hit.file,
      }));
    }
  } catch {
    results.value = [];
  } finally {
    searching.value = false;
  }
}

async function pick(hit: SearchHit) {
  if (fetching.value) return;
  fetching.value = true;
  selectedKey.value = hit.key;
  try {
    let result: LyricFetchResult | null = null;
    if (hit.provider === "netease" && hit.neteaseId) {
      const content = await lyricFromNetease(hit.neteaseId);
      result = content ? { content, sourceId: `ncm/${hit.neteaseId}` } : null;
    } else if (hit.provider === "qq" && hit.qqMid) {
      result = await lyricFromQqBest({ qqMid: hit.qqMid, qqId: hit.qqId });
    } else if (hit.provider === "amll" && hit.file) {
      const content = await lyricFromAmllFile(hit.file);
      result = content ? { content, sourceId: `amll/${hit.file}` } : null;
    }
    if (!result?.content.trim()) {
      pushToast("error", t("lyricsEditor.noLyricsFound"));
      return;
    }
    emit("pick", { ...result, provider: hit.provider });
    onClose();
  } catch {
    pushToast("error", t("lyricsEditor.noLyricsFound"));
  } finally {
    fetching.value = false;
  }
}

function onClose() {
  query.value = "";
  results.value = [];
  selectedKey.value = null;
  emit("close");
}
</script>

<template>
  <div v-if="open" class="fixed inset-0 z-[70] grid place-items-center overflow-hidden bg-media-shadow/70 p-4" @pointerdown.self="onClose">
    <div class="ak-frame flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden border border-line bg-surface p-5">
      <div class="flex items-center justify-between">
        <h3 class="text-sm font-bold uppercase tracking-[0.2em]">{{ t("lyricsEditor.searchTitle") }}</h3>
        <button type="button" class="grid h-8 w-8 place-items-center text-dim hover:text-fg" @click="onClose"><X :size="16" /></button>
      </div>
      <p class="mt-2 text-[12px] text-dim">{{ t("lyricsEditor.searchHint") }}</p>

      <div class="mt-4 flex gap-2">
        <LayeredSelect v-model="provider" :options="providerOptions" :label="t('lyricsEditor.providerLabel')" variant="box" class="w-32" />
        <form class="flex flex-1 gap-2" @submit.prevent="doSearch">
          <input ref="input" v-model="query" :placeholder="t('lyricsEditor.searchPlaceholder')" class="h-10 min-w-0 flex-1 border border-line bg-bg px-3 text-sm text-fg outline-none focus:border-accent" />
          <button type="submit" class="ak-clip-tr flex h-10 items-center gap-2 border border-line px-4 text-[13px] font-semibold transition-colors hover:border-accent hover:text-accent disabled:opacity-50" :disabled="searching || !query.trim()"><Search :size="15" />{{ searching ? t("lyricsEditor.searching") : t("library.search") }}</button>
        </form>
      </div>

      <div class="mt-4 min-h-0 flex-1 overflow-y-auto">
        <div v-if="searching" class="flex items-center gap-2 font-mono text-[12px] uppercase tracking-[0.2em] text-accent"><span class="ak-pulse" style="width: 12px; height: 12px"></span>{{ t("lyricsEditor.searching") }}</div>
        <div v-else-if="results.length === 0" class="py-8 text-center text-xs text-muted">{{ t("lyricsEditor.searchEmpty") }}</div>
        <div v-else class="grid gap-2">
          <button
            v-for="hit in results"
            :key="hit.key"
            type="button"
            class="ak-clip-tr flex min-w-0 items-center gap-3 border border-line p-2 text-left transition-colors hover:border-accent"
            :class="{ 'border-accent bg-accent/5': selectedKey === hit.key }"
            :disabled="fetching"
            @click="pick(hit)"
          >
            <span class="grid h-10 w-10 shrink-0 place-items-center overflow-hidden border border-line bg-bg text-lg font-black text-media/90" :style="{ backgroundColor: 'var(--color-accent)' }">{{ hit.title.charAt(0) }}</span>
            <span class="min-w-0">
              <span class="block break-all text-sm font-semibold">{{ hit.title }}</span>
              <span class="block break-all text-xs text-muted">{{ hit.artist }}<template v-if="hit.album"> · {{ hit.album }}</template></span>
            </span>
            <span v-if="fetching && selectedKey === hit.key" class="ml-auto shrink-0 text-[11px] text-accent">{{ t("lyricsEditor.downloading") }}</span>
          </button>
        </div>
      </div>

      <div class="mt-5 flex justify-end gap-3">
        <button type="button" class="ak-clip-tr h-10 border border-line px-4 text-[13px] font-semibold" @click="onClose">{{ t("lyricsEditor.close") }}</button>
      </div>
    </div>
  </div>
</template>
