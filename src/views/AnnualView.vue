<!--
 Copyright 2026 Atemukesu
 SPDX-License-Identifier: GPL-3.0-only
-->
<script setup lang="ts">
import { computed, ref, onMounted, onUnmounted, watch } from "vue";
import { ArrowLeft, ArrowRight, Play, RotateCcw, ListMusic, AudioLines } from "@lucide/vue";
import { useI18n } from "vue-i18n";
import { usePlayerStore, type Track } from "../stores/player";
import { profileKeyForTrack, useProfileStore } from "../stores/profile";
import AnnualJourney from "../components/AnnualJourney.vue";
import AnnualLandscape from "../components/AnnualLandscape.vue";
import { initial, pad } from "../lib/format";
import { albumKey, groupKeys, isUnknownGroup } from "../lib/grouping";
import { requestMeta as vRequestMeta } from "../directives/requestMeta";

defineProps<{ loading: boolean }>();
const emit = defineEmits<{ browse: []; back: [] }>();
const { t, locale } = useI18n();
const profile = useProfileStore();
const player = usePlayerStore();
const library = computed(() => {
  const tracks = new Map<string, Track>();
  for (const track of player.tracks) {
    const key = profileKeyForTrack(track);
    if (key) tracks.set(key, track);
  }
  return tracks;
});

const report = computed(() => {
  const totals = new Map<Track, number>();
  // The release window only controls visibility. All library plays count.
  let plays = 0;
  for (const [key, track] of library.value) {
    const count = profile.profile.playCounts[key] ?? 0;
    if (count > 0) {
      totals.set(track, count);
      plays += count;
    }
  }
  const collectionOnly = !plays && library.value.size > 0;
  if (collectionOnly) {
    for (const track of library.value.values()) totals.set(track, 0);
  }
  const artists = new Map<string, number>();
  const albums = new Map<string, { title: string; plays: number; songs: Track[] }>();
  let repeated = 0;
  for (const [track, count] of totals) {
    const weight = collectionOnly ? 1 : count;
    if (count > 1) repeated++;
    const title = albumKey(track.album ?? "");
    if (title) {
      const album = albums.get(title) ?? { title, plays: 0, songs: [] };
      album.plays += weight;
      album.songs.push(track);
      albums.set(title, album);
    }
    for (const name of groupKeys(track, "artists")) {
      if (!isUnknownGroup(name)) artists.set(name, (artists.get(name) ?? 0) + weight);
    }
  }
  const names = [...artists].sort((a, b) => b[1] - a[1]);
  const ranked = [...totals].sort((a, b) => b[1] - a[1]);
  const records = [...albums.values()].sort((a, b) => b.plays - a.plays);
  const liked = new Set(profile.favorites.map(key => library.value.get(key)));
  const hearts = ranked.filter(([track]) => liked.has(track));
  return {
    collectionOnly, plays, tracks: totals.size,
    artist: names[0], names, records, repeated, hearts, top: ranked.slice(0, 5),
  };
});
const replayShare = computed(() => new Intl.NumberFormat(locale.value, { style: "percent", maximumFractionDigits: 1 })
  .format((report.value.plays - report.value.tracks) / report.value.plays));
const content = ref<HTMLElement>();
const step = ref(0);
const pages = computed(() => {
  const list = ["intro"];
  if (library.value.size) list.push("collection");
  if (report.value.collectionOnly) {
    if (report.value.names.length) list.push("lineup");
    if (report.value.records.length) list.push("album");
    list.push("playlist");
  }
  if (report.value.plays) {
    list.push("plays");
    if (report.value.repeated && report.value.tracks > 1) list.push("repeat");
    if (report.value.artist) list.push("artist");
    if (report.value.names.length > 1) list.push("lineup");
    if (report.value.records.length) list.push("album");
    if (report.value.hearts.length) list.push("hearts");
    list.push("song", "playlist", "recap");
  }
  return list;
});
const page = computed(() => pages.value[step.value]);
const scene = computed(() => {
  switch (page.value) {
    case "intro": return "lake";
    case "collection": case "plays": case "repeat": return "rail";
    case "artist": case "lineup": case "album": return "city";
    case "recap": return "beacon";
    default: return "studio";
  }
});
const favorite = computed(() => report.value.top[0]?.[0]);
const artistTrack = computed(() => report.value.top.find(([track]) =>
  groupKeys(track, "artists").includes(report.value.artist?.[0]))?.[0]);
onMounted(() => window.addEventListener("keydown", onKey));
onUnmounted(() => window.removeEventListener("keydown", onKey));
watch(page, () => { if (content.value) content.value.scrollTop = 0; });
watch(pages, (next, prev) => {
  const index = next.indexOf(prev[step.value]);
  step.value = Math.max(0, index);
});

function move(delta: number) {
  step.value = Math.max(0, Math.min(pages.value.length - 1, step.value + delta));
}
function onKey(event: KeyboardEvent) {
  if (event.target instanceof HTMLSelectElement || event.altKey || event.metaKey || event.ctrlKey) return;
  if (event.key === "Escape") emit("back");
  if (event.key === "ArrowLeft") move(-1);
  if (event.key === "ArrowRight") move(1);
}
function atEdge(el: HTMLElement, direction: number) {
  return direction > 0
    ? el.scrollTop + el.clientHeight >= el.scrollHeight - 2
    : el.scrollTop <= 2;
}

// Keep a trackpad gesture (including its momentum) on a single page.
let lastWheel = -Infinity;
let wheelDistance = 0;
let wheelMode: "pending" | "scroll" | "turned" = "pending";
function onWheel(event: WheelEvent) {
  const el = content.value;
  if (!el || event.ctrlKey || event.metaKey || event.target instanceof HTMLSelectElement) return;
  const horizontal = Math.abs(event.deltaX) > Math.abs(event.deltaY);
  const delta = horizontal ? event.deltaX : event.deltaY;
  if (!delta) return;
  if (event.timeStamp - lastWheel > 180) {
    wheelDistance = 0;
    wheelMode = !horizontal && !atEdge(el, delta) ? "scroll" : "pending";
  }
  lastWheel = event.timeStamp;
  const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? el.clientHeight : 1;
  if (wheelMode === "scroll") {
    if (!el.contains(event.target as Node)) el.scrollTop += event.deltaY * unit;
    return;
  }
  event.preventDefault();
  if (wheelMode === "turned") return;
  wheelDistance += delta * unit;
  if (Math.abs(wheelDistance) >= 36) {
    wheelMode = "turned";
    move(Math.sign(wheelDistance));
  }
}

let swipe: { x: number; y: number; top: boolean; bottom: boolean } | null = null;
function touchStart(event: TouchEvent) {
  const el = content.value;
  if (!el || event.touches.length !== 1) {
    swipe = null;
    return;
  }
  const { clientX: x, clientY: y } = event.touches[0];
  swipe = { x, y, top: atEdge(el, -1), bottom: atEdge(el, 1) };
}
function touchEnd(event: TouchEvent) {
  const start = swipe;
  swipe = null;
  if (!start || event.touches.length) return;
  const dx = start.x - event.changedTouches[0].clientX;
  const dy = start.y - event.changedTouches[0].clientY;
  const horizontal = Math.abs(dx) > Math.abs(dy);
  const distance = horizontal ? dx : dy;
  if (Math.abs(distance) < 50) return;
  if (!horizontal && !(dy > 0 ? start.bottom : start.top)) return;
  if (event.cancelable) event.preventDefault();
  move(Math.sign(distance));
}
function play(track: Track) {
  player.playInQueue(report.value.top.map(([item]) => item), track);
  emit("back");
}
</script>

<template>
  <div class="yearbook" :class="page" :aria-label="t('annual.title')" @wheel="onWheel">
    <div class="vista" aria-hidden="true">
      <Transition name="journey">
        <AnnualLandscape v-if="scene === 'lake'" key="lake" />
        <AnnualJourney v-else :key="scene" :scene="scene" />
      </Transition>
    </div>
    <header>
      <button class="back" @click="emit('back')"><ArrowLeft :size="17"/>{{ t("annual.close") }}</button>
      <span class="brand"><AudioLines :size="20"/> WELKIN</span>
      <span class="scope">{{ t(report.collectionOnly ? "annual.collection" : "annual.all") }}</span>
    </header>
    <main ref="content" @touchstart.passive="touchStart" @touchend="touchEnd" @touchcancel="swipe = null" aria-live="polite">
      <section :key="page">
        <div class="chapter">{{ pad(step + 1) }} <i></i> {{ t("annual.chapters." + page) }}</div>
        <template v-if="page === 'intro'">
          <p v-if="profile.nickname" class="nickname">{{ profile.nickname }}</p>
          <h1>2026</h1>
          <h2>{{ t("annual.title") }}</h2>
          <p>{{ !library.size ? t(loading ? "library.loading" : "annual.empty") : t("annual.archive") }}</p>
          <button v-if="library.size || !loading" class="action ak-clip-tr" @click="library.size ? move(1) : emit('browse')">
            {{ t(library.size ? "annual.start" : "annual.browse") }} <ArrowRight :size="20"/>
          </button>
          <small v-if="!report.collectionOnly && library.size">{{ t("annual.lifetime") }}</small>
        </template>
        <template v-else-if="page === 'collection'">
          <h2>{{ t("annual.collection") }}</h2>
          <h1>{{ library.size.toLocaleString(locale) }}</h1>
          <p v-if="report.collectionOnly">{{ t("annual.shelf", {count:library.size}) }}</p>
          <p v-else-if="library.size === report.tracks">{{ t("annual.complete") }}</p>
          <p v-else>{{ t("annual.coverage", {played:report.tracks, left:library.size - report.tracks}) }}</p>
        </template>
        <template v-else-if="page === 'plays'">
          <h2>{{ t("annual.plays") }}</h2>
          <h1>{{ report.plays.toLocaleString(locale) }}</h1>
          <p>{{ t("annual.variety", {count: report.tracks}) }}</p>
        </template>
        <template v-else-if="page === 'repeat'">
          <h2>{{ t("annual.repeat") }}</h2>
          <h1>{{ replayShare }}</h1>
          <p>{{ t("annual.returned", {count:report.repeated, plays:report.plays - report.tracks}) }}</p>
        </template>
        <template v-else-if="page === 'artist' && report.artist">
          <h2>{{ t("annual.artist") }}</h2>
          <img v-if="artistTrack?.cover" class="portrait" :src="artistTrack.cover" alt="" />
          <h1>{{ report.artist[0] }}</h1>
          <p>{{ t("annual.together", {count: report.artist[1]}) }}</p>
        </template>
        <template v-else-if="page === 'lineup'">
          <h2>{{ t(report.collectionOnly ? "annual.byArtist" : "annual.lineup", {count:report.names.length}) }}</h2>
          <ol class="bill">
            <li v-for="([name, count], i) in report.names.slice(0,5)" :key="name" :style="{'--i':i}">
              <b>{{ pad(i+1) }}</b>
              <strong :class="{ lengthy: name.length > 12 }">{{ name }}</strong>
              <span>{{ count }} {{ t(report.collectionOnly ? "annual.songs" : "stats.unit") }}</span>
            </li>
          </ol>
        </template>
        <template v-else-if="page === 'album'">
          <h2>{{ t(report.collectionOnly ? "annual.byAlbum" : "annual.albums", {count:report.records.length}) }}</h2>
          <ol class="jackets">
            <li v-for="(album, i) in report.records.slice(0,5)" :key="album.title" v-request-meta="album.songs[0]" :style="{'--i':i}" tabindex="0">
              <span class="art" :style="{backgroundColor:album.songs[0].color}">
                <img v-if="album.songs[0].cover" :src="album.songs[0].cover" alt="" />
                <span v-else>{{ initial({title:album.title}) }}</span>
              </span>
              <b>{{ pad(i+1) }}</b>
              <strong :title="album.title">{{ album.title }}</strong>
              <span>{{ album.plays }} {{ t(report.collectionOnly ? "annual.songs" : "stats.unit") }}</span>
            </li>
          </ol>
        </template>
        <template v-else-if="page === 'hearts'">
          <h2>{{ t("annual.hearts", {count:report.hearts.length}) }}</h2>
          <h1>{{ report.hearts[0][0].title }}</h1>
          <p>{{ t("annual.liked", {count:report.hearts[0][1]}) }}</p>
        </template>
        <template v-else-if="page === 'song' && favorite">
          <h2>{{ t("annual.favorite") }}</h2>
          <div v-request-meta="favorite" class="sleeve" :style="{backgroundColor:favorite.color}">
            <img v-if="favorite.cover" :src="favorite.cover" alt=""/>
            <template v-else>{{ initial(favorite) }}</template>
          </div>
          <h1>{{ favorite.title }}</h1>
          <p>{{ favorite.artist ? favorite.artist + " · " : "" }}{{ t("annual.repeats", {count:report.top[0][1]}) }}</p>
        </template>
        <template v-else-if="page === 'playlist' && favorite">
          <h2>{{ t("annual.tracks") }}</h2>
          <div class="list">
            <button v-for="([track, count], i) in report.top" :key="track.id" v-request-meta="track" @click="play(track)" :style="{'--i':i}" :title="track.title">
              <b>{{ pad(i+1) }}</b>
              <span class="tile" :style="{backgroundColor:track.color}">
                <img v-if="track.cover" :src="track.cover" alt=""/>
                <template v-else>{{ initial(track) }}</template>
              </span>
              <span class="grid min-w-0 flex-1"><strong class="truncate">{{ track.title }}</strong><span class="truncate text-xs">{{ track.artist }}</span></span>
              <span v-if="!report.collectionOnly" class="times">{{ count }} {{ t("stats.unit") }}</span>
            </button>
          </div>
          <button class="action ak-clip-tr" @click="play(favorite)"><Play :size="18" />{{ t("annual.replay") }}</button>
        </template>
        <template v-else-if="page === 'recap' && favorite">
          <div class="ticket">
            <h2>{{ profile.nickname || t("annual.recap") }}</h2>
            <p>{{ t("annual.summary", {plays:report.plays, tracks:report.tracks}) }}</p>
            <dl>
              <dt>{{ t("annual.favorite") }}</dt><dd>{{ favorite.title }}</dd>
              <template v-if="report.artist"><dt>{{ t("annual.artist") }}</dt><dd>{{ report.artist[0] }}</dd></template>
              <template v-if="report.records.length"><dt>{{ t("annual.record") }}</dt><dd>{{ report.records[0].title }}</dd></template>
            </dl>
            {{ t("annual.outro") }}
          </div>
          <button class="action ak-clip-tr" @click="step = 0"><RotateCcw :size="18"/>{{ t("annual.again") }}</button>
        </template>
      </section>
    </main>
    <footer>
      <label class="contents">
        <ListMusic :size="19"/>{{ t("annual.contents") }}
        <select v-model.number="step" :aria-label="t('annual.contents')">
          <option v-for="(name,i) in pages" :key="name" :value="i">{{ pad(i+1) }}　{{ t("annual.chapters." + name) }}</option>
        </select>
      </label>
      <div class="folio">{{ pad(step+1) }} <span><i :style="{width: ((step+1)/pages.length*100) + '%'}"></i></span> {{ pad(pages.length) }}</div>
      <span v-if="pages.length > 1" class="hint">
        <span>{{ t("annual.scroll") }}</span><span>{{ t("annual.swipe") }}</span>
      </span>
    </footer>
  </div>
</template>

<style scoped>
.yearbook {
  --ink:#fff8e8; --gold:#ffd39b; --rule:#fff4d83d; --night:#081729;
  --margin:clamp(24px,6vw,120px);
  position:fixed; inset:0; isolation:isolate; overflow:hidden;
  display:grid; grid-template-rows:auto minmax(0,1fr) auto;
  padding:env(safe-area-inset-top) var(--margin) env(safe-area-inset-bottom);
  background:var(--night); color:var(--ink); font-size:14px; line-height:1.6;
}
.vista,.vista::after { position:absolute; inset:0; pointer-events:none }
.vista { z-index:-1; overflow:hidden }
.vista::after {
  content:""; background:linear-gradient(90deg,var(--night) 0%,#081729ec 19%,#081729bd 49%,transparent 68%),
    linear-gradient(0deg,var(--night),transparent 21%,transparent 77%,#08172999);
}
.vista .landscape { width:max(100%,167vh); height:auto; left:auto; top:50%; translate:0 -50% }
.journey-enter-active,.journey-leave-active { transition:opacity .85s ease, transform 1.15s ease-out }
.journey-enter-from { opacity:0; transform:scale(1.08) translateX(2%) }
.journey-leave-to { opacity:0; transform:scale(1.05) translateX(-2%) }
@media (prefers-reduced-motion:reduce) {
  .journey-enter-active,.journey-leave-active { transition:none }
}
header,footer { display:grid; grid-template-columns:1fr auto 1fr; align-items:center; min-height:clamp(62px,10vh,98px) }
header { border-bottom:1px solid var(--rule) }
footer { border-top:1px solid var(--rule) }
.back,.brand,.contents,.action,.folio,.chapter { display:flex; align-items:center; gap:12px }
.back,.contents { justify-self:start; padding-block:10px }
.brand { letter-spacing:.28em; font-weight:800; font-size:13px }
.brand svg,.chapter,.folio,.ticket b { color:var(--gold) }
.scope,.hint { justify-self:end }
.scope { letter-spacing:.12em; font-size:12px }
.hint { font-size:12px; color:#bcc6d2; text-align:right }
.hint span:last-child { display:none }
@media (pointer:coarse) {
  .hint span:first-child { display:none }
  .hint span:last-child { display:inline }
}
.contents { position:relative }
select { position:absolute; inset:0; width:100%; opacity:0; cursor:pointer; background:var(--night); color:var(--ink) }
.contents:hover,.back:hover { color:var(--gold) }
:focus-visible,.contents:focus-within { outline:2px solid var(--gold); outline-offset:3px }
.folio { font:13px monospace }
.folio span { width:clamp(52px,13vw,200px); height:1px; background:var(--rule) }
.folio i { display:block; height:100%; background:currentColor; transition:width .45s }
main { display:flex; overflow:auto; overscroll-behavior:contain; touch-action:pan-y; padding:24px 0 }
section { position:relative; margin:auto 0; padding-left:3vw; width:51%; overflow-wrap:anywhere }
.chapter { margin-bottom:clamp(15px,3vh,36px); font:600 13px var(--font-sans); letter-spacing:.18em }
.chapter i { width:40px; height:1px; background:currentColor }
h1,h2 { text-wrap:balance; line-height:1.24 }
h1 { font:italic 500 clamp(68px,10vw,168px)/1.14 Georgia,"Times New Roman",serif; letter-spacing:-.04em; margin:12px 0; font-variant-numeric:lining-nums }
h2 { font-weight:600; font-size:clamp(20px,2.5vw,40px); letter-spacing:.04em }
.intro h1 { font-size:min(15vw,21vh); margin:0 0 10px; line-height:1 }
.intro h2 { font-size:clamp(30px,3.45vw,62px); letter-spacing:.1em; font-weight:700 }
p { margin-top:18px; color:#e1e5eb; font-size:clamp(15px,1.35vw,21px) }
.nickname { color:var(--gold); margin:0 0 8px }
small { display:block; margin-top:22px; color:#bcc6d2; font-size:12px }
.action { margin-top:clamp(20px,4vh,44px); background:var(--gold); color:var(--night); padding:13px 24px; gap:22px; font-weight:700; transition:background .3s }
.action:hover { background:var(--ink) }
:is(.artist,.song,.hearts) h1 { font:700 clamp(34px,5vw,82px)/1.24 var(--font-sans); margin-top:28px; letter-spacing:0 }
.sleeve,.portrait { position:absolute; left:125%; top:50%; translate:0 -50%; width:min(23vw,42vh); aspect-ratio:1; object-fit:cover; border:7px solid var(--ink); box-shadow:0 12px 38px #050c2080; rotate:5deg }
.sleeve { display:grid; place-items:center; font-size:7vw; font-weight:900 }
.sleeve img,.tile img { width:100%; height:100%; object-fit:cover }
/* Artist names share the skyline like lettering on a concert poster. */
.bill {
  display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:clamp(22px,4vh,48px) 6%;
  margin:5vh 0 2vh; text-shadow:0 3px 12px var(--night);
}
.bill li { position:relative; padding-left:1.6em; align-self:center; color:var(--gold); rotate:-3deg; min-width:0 }
.bill li:first-child { grid-column:1/-1; margin-left:11%; color:var(--ink) }
.bill li:nth-child(3) { translate:0 -14px; color:#acdae5 }
.bill li:nth-child(4) { margin-left:14%; color:#f2b6a4 }
.bill li:nth-child(5) { translate:0 -8px; color:var(--ink) }
.bill b { position:absolute; top:0; left:0; font:italic 17px Georgia,serif }
.bill strong { display:block; font-size:clamp(23px,3.5vw,60px); font-weight:900; line-height:1.18; letter-spacing:.015em }
.bill li:first-child strong { font-size:clamp(38px,6vw,106px); letter-spacing:.04em }
.bill li:nth-child(n+4) strong { font-size:clamp(19px,2.5vw,40px) }
.bill li:nth-child(n+2) strong.lengthy { font-size:clamp(16px,2vw,32px); text-wrap:balance }
.bill span { display:flex; align-items:center; gap:8px; margin-top:5px; font-size:12px }
.bill span::before { content:""; display:block; width:25px; height:1px; background:currentColor }
.bill li:first-child::after { content:"✦"; position:absolute; right:7%; bottom:-.35em; font:32px Georgia; color:var(--gold) }

/* Two featured sleeves and a lower fan of three. */
.jackets {
  display:flex; align-items:center; flex-wrap:wrap; justify-content:center;
  margin:clamp(20px,4vh,42px) auto 0; width:min(94%,56vh); isolation:isolate;
}
.jackets li {
  position:relative; width:31%; background:#fff6dc; color:#192438; padding:1.5%;
  box-shadow:0 4px 16px #020f2470; rotate:var(--angle); font-size:11px;
  line-height:1.35; transition:scale .25s,rotate .25s;
}
.jackets li:first-child { --angle:-8deg; width:43%; z-index:1 }
.jackets li:nth-child(2) { --angle:7deg; width:36%; margin-left:4%; background:#e6efea }
.jackets li:nth-child(3) { --angle:5deg; margin-top:6% }
.jackets li:nth-child(4) { --angle:-6deg; background:#ffe9cb }
.jackets li:nth-child(5) { --angle:10deg; margin-top:-7% }
.jackets li:is(:hover,:focus) { z-index:3; scale:1.07; rotate:0deg }
.jackets li:is(:hover,:focus) strong { white-space:normal }
.jackets b { position:absolute; top:-6px; left:-5px; background:#f7c386; font:italic 17px Georgia,serif; padding:1px 6px }
.jackets strong { display:block; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; font-size:14px; margin:4px 0 1px }
.art { display:grid; place-items:center; aspect-ratio:1; position:relative; overflow:hidden; color:#fff9dd }
.art img { position:absolute; width:100%; height:100%; object-fit:cover }
.art span { display:grid; place-items:center; width:75%; height:75%; border:1px solid; border-radius:50%; font:800 clamp(22px,4vh,54px)/1 var(--font-sans); box-shadow:0 0 0 4px #ffffff38,0 0 0 10px #ffffff20,0 0 0 17px #ffffff15 }

/* A setlist assembled from individual strips of paper. */
.list { display:flex; flex-direction:column; gap:clamp(5px,.85vh,12px); margin:clamp(20px,3.5vh,42px) 0 0; width:min(100%,560px) }
.list button {
  display:flex; align-items:center; position:relative; width:86%; gap:12px; text-align:left;
  padding:5px 14px; background:#fff3d7; color:#1e2b46; box-shadow:0 3px 9px #03081866;
  rotate:var(--angle); transition:scale .2s, rotate .2s;
}
.list button:nth-child(1) { --angle:-3deg; margin-left:3%; background:#ffd598 }
.list button:nth-child(2) { --angle:2deg; margin-left:11% }
.list button:nth-child(3) { --angle:-1deg; background:#dfeaed }
.list button:nth-child(4) { --angle:3deg; margin-left:7% }
.list button:nth-child(5) { --angle:-2deg; margin-left:2% }
.list button:first-child::after,.list button:nth-child(4)::after { content:""; position:absolute; right:9%; top:-6px; width:22%; height:13px; background:#e8c99ab5; rotate:6deg }
.list button:hover,.list button:focus-visible { z-index:2; scale:1.04; rotate:0deg }
.list b { color:#9d452f; font:italic bold 24px Georgia,serif; border-bottom:2px solid; rotate:-8deg }
.list strong { font:700 clamp(15px,1.65vw,22px)/1.3 "Kaiti SC","KaiTi",cursive,var(--font-sans); letter-spacing:.03em }
.times { font:italic bold 13px Georgia,var(--font-sans); white-space:nowrap }
.tile { flex:none; width:clamp(34px,6vh,60px); aspect-ratio:1; display:grid; place-items:center; color:white }
.playlist .action { margin-top:clamp(20px,3.5vh,40px) }
.ticket dl { margin:20px 0; border-block:1px solid var(--rule); padding-bottom:14px }
.ticket dt { font-size:12px; color:var(--gold); margin-top:12px }
.ticket dd { font-size:clamp(17px,2vw,30px); font-weight:600 }
@media(max-aspect-ratio:6/5),(max-width:700px) {
  .yearbook { --margin:5vw }
  .bill { width:92%; margin-inline:auto }
  .jackets { width:min(90%,54vh) }
  .jackets strong { font-size:12px }
  .list button { gap:7px; padding:5px 9px }
  .list b { font-size:19px }
  .times { font-size:12px }
  .vista .landscape { width:max(115vw,92vh); top:-5vh; right:-7vh; translate:0 0 }
  .vista::after { background:linear-gradient(#081729b0,transparent 16%,transparent 31%,#081729d9 43%,var(--night) 55%) }
  header,footer { min-height:62px }
  .brand { font-size:11px; gap:6px }
  .back,.contents { gap:5px; font-size:12px }
  .scope { font-size:11px; letter-spacing:0 }
  .folio { gap:7px }
  main { padding:16px 0 }
  section { width:100%; padding:0; margin:auto 0 3vh }
  .intro h1 { font-size:min(24vw,12vh) }
  .intro h2 { font-size:clamp(25px,6vw,38px) }
  h1 { font-size:17vw }
  .chapter { margin-bottom:12px }
  .intro small { margin-top:14px }
  .action { margin-top:18px; padding:11px 19px }
  p { margin-top:12px }
  .sleeve,.portrait { width:min(30vw,16vh); left:auto; right:14%; top:-4vh; translate:0 -100%; border-width:4px }
  :is(.lineup,.album,.playlist,.recap) .vista::after { background:linear-gradient(#081729cc,transparent 17%,#081729da 33%,var(--night) 54%) }
}
@media(max-height:600px) {
  .vista .landscape { filter:brightness(.42) }
  .sleeve,.portrait { display:none }
  section { margin-block:auto }
  header,footer { min-height:52px }
}
@media(prefers-reduced-motion:no-preference) {
  section { animation:reveal .55s ease-out }
  .list button,.bill li,.jackets li { animation:place .52s calc(.085s * var(--i)) backwards }
  @keyframes place { from { opacity:0; transform:translateY(-20px) rotate(-5deg) scale(.88) } }
  @keyframes reveal { from { opacity:0; transform:translateY(14px) } }
}
</style>
