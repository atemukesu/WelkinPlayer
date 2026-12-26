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
  const months = Array<number>(12).fill(0);
  const leaders: Array<{ track: Track; count: number } | undefined> = [];
  const presence = new Map<Track, number[]>();
  let plays = 0;
  months.forEach((_, index) => {
    const counts = profile.profile.monthlyPlays?.["2026-" + pad(index + 1)] ?? {};
    for (const [key, count] of Object.entries(counts)) {
      const track = library.value.get(key);
      if (!track) continue;
      totals.set(track, (totals.get(track) ?? 0) + count);
      plays += count;
      months[index] += count;
      if (count > (leaders[index]?.count ?? 0)) leaders[index] = { track, count };
      const dates = presence.get(track) ?? [];
      dates.push(index);
      presence.set(track, dates);
    }
  });

  // Older profiles only have lifetime counts. Keep the monthly charts empty
  // instead of assigning those plays to an arbitrary month.
  const dated = plays > 0;
  if (!dated) {
    for (const [key, track] of library.value) {
      const count = profile.profile.playCounts[key] ?? 0;
      if (count > 0) {
        totals.set(track, count);
        plays += count;
      }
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
  const companion = ranked.map(([track]) => ({ track, dates: presence.get(track) ?? [] }))
    .sort((a, b) => b.dates.length - a.dates.length)[0];
  const liked = new Set(profile.favorites.map(key => library.value.get(key)));
  const hearts = ranked.filter(([track]) => liked.has(track));
  return {
    dated, collectionOnly, months, leaders, companion, peak: Math.max(...months), plays, tracks: totals.size,
    artist: names[0], names, records, repeated, hearts, top: ranked.slice(0, 5),
  };
});
function monthName(index: number) {
  return new Intl.DateTimeFormat(locale.value, { month: "long" }).format(new Date(2000, index, 1));
}
const peakIndex = computed(() => report.value.months.indexOf(report.value.peak));
const selectedMonth = ref<number>();
const monthIndex = computed(() => selectedMonth.value ?? peakIndex.value);
const leader = computed(() => report.value.leaders[monthIndex.value]);
const activeMonths = computed(() => report.value.months.filter(Boolean).length);
const replayShare = computed(() => new Intl.NumberFormat(locale.value, { style: "percent", maximumFractionDigits: 1 })
  .format((report.value.plays - report.value.tracks) / report.value.plays));
const content = ref<HTMLElement>();
const step = ref(0);
const pages = computed(() => {
  const list = ["intro"];
  if (!report.value.dated && library.value.size) list.push("collection");
  if (report.value.collectionOnly) {
    if (report.value.names.length) list.push("lineup");
    if (report.value.records.length) list.push("album");
    list.push("playlist");
  }
  if (report.value.plays) {
    list.push("plays");
    if (activeMonths.value > 1) list.push("month", "timeline");
    if (report.value.repeated && report.value.tracks > 1) list.push("repeat");
    if (report.value.companion.dates.length > 1) list.push("companion");
    if (report.value.artist) list.push("artist");
    if (report.value.names.length > 1) list.push("lineup");
    if (report.value.records.length) list.push("album");
    if (report.value.hearts.length) list.push("hearts");
    list.push("song", "playlist", "recap");
  }
  return list;
});
const page = computed(() => pages.value[step.value]);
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
let startX = 0;
let startY = 0;
function touchStart(event: TouchEvent) {
  startX = event.touches[0].clientX;
  startY = event.touches[0].clientY;
}
function touchEnd(event: TouchEvent) {
  const dx = event.changedTouches[0].clientX - startX;
  const dy = event.changedTouches[0].clientY - startY;
  if (Math.abs(dx) > Math.max(50, Math.abs(dy))) move(dx < 0 ? 1 : -1);
}
function play(track: Track) {
  player.playInQueue(report.value.top.map(([item]) => item), track);
  emit("back");
}
</script>

<template>
  <div class="yearbook" :class="page" :aria-label="t('annual.title')">
    <div class="vista" aria-hidden="true">
      <AnnualLandscape />
    </div>
    <header>
      <button class="back" @click="emit('back')"><ArrowLeft :size="17"/>{{ t("annual.close") }}</button>
      <span class="brand"><AudioLines :size="20"/> WELKIN</span>
      <span class="scope">{{ report.dated ? "2026" : t(report.collectionOnly ? "annual.collection" : "annual.all") }}</span>
    </header>
    <main ref="content" @touchstart.passive="touchStart" @touchend.passive="touchEnd" aria-live="polite">
      <section :key="page">
        <div class="chapter">{{ pad(step + 1) }} <i></i> {{ t("annual.chapters." + page) }}</div>
        <template v-if="page === 'intro'">
          <p v-if="profile.nickname" class="nickname">{{ profile.nickname }}</p>
          <h1>2026</h1>
          <h2>{{ t("annual.title") }}</h2>
          <p>{{ !library.size ? t(loading ? "library.loading" : "annual.empty") : t(report.dated ? "annual.intro" : "annual.archive") }}</p>
          <button v-if="library.size || !loading" class="action ak-clip-tr" @click="library.size ? move(1) : emit('browse')">
            {{ t(library.size ? "annual.start" : "annual.browse") }} <ArrowRight :size="20"/>
          </button>
          <small v-if="!report.collectionOnly && library.size">{{ t(report.dated ? "annual.note" : "annual.lifetime") }}</small>
        </template>
        <template v-else-if="page === 'collection'">
          <h2>{{ t("annual.collection") }}</h2>
          <h1>{{ library.size.toLocaleString(locale) }}</h1>
          <p>{{ t("annual.shelf", {count:library.size}) }}</p>
        </template>
        <template v-else-if="page === 'plays'">
          <h2>{{ t("annual.plays") }}</h2>
          <h1>{{ report.plays.toLocaleString(locale) }}</h1>
          <p>{{ t("annual.variety", {count: report.tracks}) }}</p>
        </template>
        <template v-else-if="page === 'month'">
          <h2>{{ t("annual.peak") }}</h2>
          <h1>{{ monthName(peakIndex) }}</h1>
          <p>{{ t("annual.monthly", {count: report.peak}) }}</p>
        </template>
        <template v-else-if="page === 'timeline'">
          <h2>{{ t("annual.timeline", {count: activeMonths}) }}</h2>
          <div class="bars">
            <button v-for="(count, i) in report.months" :key="i" :disabled="!count"
              :aria-pressed="i === monthIndex" :aria-label="monthName(i)" @click="selectedMonth = i">
              <i :style="{height: (count / report.peak * 90) + '%', '--i':i}"></i>{{ pad(i+1) }}
            </button>
          </div>
          <div v-if="leader" :key="monthIndex" class="detail">
            {{ monthName(monthIndex) }} · {{ report.months[monthIndex] }} {{ t("stats.unit") }}
            <p>{{ t("annual.leader", {song:leader.track.title, count:leader.count}) }}</p>
          </div>
        </template>
        <template v-else-if="page === 'repeat'">
          <h2>{{ t("annual.repeat") }}</h2>
          <h1>{{ replayShare }}</h1>
          <p>{{ t("annual.returned", {count:report.repeated, plays:report.plays - report.tracks}) }}</p>
        </template>
        <template v-else-if="page === 'companion'">
          <h2>{{ t("annual.companion") }}</h2>
          <h1>{{ report.companion.track.title }}</h1>
          <div class="months">
            <span v-for="i in 12" :key="i" :class="{active:report.companion.dates.includes(i-1)}">{{ pad(i) }}</span>
          </div>
          <p>{{ t("annual.follow", {count: report.companion.dates.length}) }}</p>
        </template>
        <template v-else-if="page === 'artist' && report.artist">
          <h2>{{ t("annual.artist") }}</h2>
          <img v-if="artistTrack?.cover" class="portrait" :src="artistTrack.cover" alt="" />
          <h1>{{ report.artist[0] }}</h1>
          <p>{{ t("annual.together", {count: report.artist[1]}) }}</p>
        </template>
        <template v-else-if="page === 'lineup'">
          <h2>{{ t(report.collectionOnly ? "annual.byArtist" : "annual.lineup", {count:report.names.length}) }}</h2>
          <ol class="ranking">
            <li v-for="([name, count], i) in report.names.slice(0,5)" :key="name" :style="{'--i':i}">
              <b>{{ pad(i+1) }}</b><strong>{{ name }}</strong>{{ count }} {{ t(report.collectionOnly ? "annual.songs" : "stats.unit") }}
            </li>
          </ol>
        </template>
        <template v-else-if="page === 'album'">
          <h2>{{ t(report.collectionOnly ? "annual.byAlbum" : "annual.albums", {count:report.records.length}) }}</h2>
          <ol class="ranking">
            <li v-for="(album, i) in report.records.slice(0,5)" :key="album.title" v-request-meta="album.songs[0]" :style="{'--i':i}">
              <span class="tile" :style="{backgroundColor:album.songs[0].color}">
                <img v-if="album.songs[0].cover" :src="album.songs[0].cover" alt="" />
                <template v-else>{{ pad(i+1) }}</template>
              </span>
              <strong>{{ album.title }}</strong>{{ album.plays }} {{ t(report.collectionOnly ? "annual.songs" : "stats.unit") }}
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
            <button v-for="([track, count], i) in report.top" :key="track.id" v-request-meta="track" @click="play(track)" :style="{'--i':i}">
              <b>{{ pad(i+1) }}</b>
              <span class="tile" :style="{backgroundColor:track.color}">
                <img v-if="track.cover" :src="track.cover" alt=""/>
                <template v-else>{{ initial(track) }}</template>
              </span>
              <span class="grid min-w-0 flex-1"><strong class="truncate">{{ track.title }}</strong><span class="truncate text-xs">{{ track.artist }}</span></span>
              <template v-if="!report.collectionOnly">{{ count }} {{ t("stats.unit") }}</template>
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
      <nav>
        <button :disabled="!step" :aria-label="t('annual.prev')" @click="move(-1)"><ArrowLeft :size="19"/></button>
        <button v-if="step+1 < pages.length" :aria-label="t('annual.next')" @click="move(1)"><ArrowRight :size="19"/></button>
        <button v-else :disabled="!step" :aria-label="t('annual.again')" @click="step = 0"><RotateCcw :size="18"/></button>
      </nav>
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
  content:""; background:linear-gradient(90deg,var(--night) 0%,#081729ec 19%,#081729bd 38%,transparent 68%),
    linear-gradient(0deg,var(--night),transparent 21%,transparent 77%,#08172999);
}
.vista .landscape { width:max(100%,167vh); height:auto; left:auto; top:50%; translate:0 -50% }
:is(.month,.timeline,.album) { --sun-height:34px }
:is(.artist,.repeat,.companion) { --sun-height:58px }
:is(.playlist,.song,.hearts,.recap) { --sun-height:-95px }
:is(.plays,.collection,.lineup) .landscape { filter:hue-rotate(-18deg) saturate(.78) }
:is(.month,.timeline,.album) .landscape { filter:sepia(.3) saturate(1.28) }
:is(.artist,.repeat,.companion) .landscape { filter:hue-rotate(28deg) brightness(.82) }
:is(.playlist,.song,.hearts,.recap) .landscape { filter:grayscale(1) sepia(.85) hue-rotate(167deg) brightness(.74) }
header,footer { display:grid; grid-template-columns:1fr auto 1fr; align-items:center; min-height:clamp(62px,10vh,98px) }
header { border-bottom:1px solid var(--rule) }
footer { border-top:1px solid var(--rule) }
.back,.brand,.contents,.action,nav,.folio,.chapter { display:flex; align-items:center; gap:12px }
.back,.contents { justify-self:start; padding-block:10px }
.brand { letter-spacing:.28em; font-weight:800; font-size:13px }
.brand svg,.chapter,.folio,.ticket b { color:var(--gold) }
.scope,nav { justify-self:end }
.scope { letter-spacing:.12em; font-size:12px }
nav { gap:0 }
nav button { padding:11px 14px; border:1px solid var(--rule) }
nav button + button { border-left:none }
nav button:disabled { opacity:.35; cursor:default }
nav button:enabled:hover { background:var(--ink); color:var(--night) }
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
:is(.artist,.song,.companion,.hearts,.month) h1 { font:700 clamp(34px,5vw,82px)/1.24 var(--font-sans); margin-top:28px; letter-spacing:0 }
.sleeve,.portrait { position:absolute; left:125%; top:50%; translate:0 -50%; width:min(23vw,42vh); aspect-ratio:1; object-fit:cover; border:7px solid var(--ink); box-shadow:0 12px 38px #050c2080; rotate:5deg }
.sleeve { display:grid; place-items:center; font-size:7vw; font-weight:900 }
.sleeve img,.tile img { width:100%; height:100%; object-fit:cover }
.bars,.months { display:flex; margin:3vh 0; gap:5px }
.bars { height:24vh }
.bars button,.months span { flex:1; display:flex; flex-direction:column; align-items:center; justify-content:end; gap:9px; font:12px monospace }
.bars i { width:55%; background:#e2edffac; min-height:3px; transform-origin:bottom }
.bars button[aria-pressed=true] i,.months .active { background:var(--gold); color:var(--night) }
.bars button:disabled { opacity:.4; cursor:default }
.months span { padding:8px 0; border:1px solid var(--rule) }
.detail { color:var(--gold) }
.detail p { margin-top:4px }
.list,.ranking { margin-top:18px }
.list button,.ranking li { display:flex; width:100%; align-items:center; gap:14px; text-align:left; padding:clamp(7px,1.4vh,18px) 0; border-bottom:1px solid var(--rule); font-size:13px }
.list button:hover,.list b,.ranking b { color:var(--gold) }
.ranking strong { flex:1; min-width:0; font-size:clamp(16px,1.8vw,28px); font-weight:600 }
.list strong { font-size:16px }
.tile { width:clamp(36px,6vh,60px); aspect-ratio:1; display:grid; place-items:center }
.ticket dl { margin:20px 0; border-block:1px solid var(--rule); padding-bottom:14px }
.ticket dt { font-size:12px; color:var(--gold); margin-top:12px }
.ticket dd { font-size:clamp(17px,2vw,30px); font-weight:600 }
@media(max-aspect-ratio:6/5),(max-width:700px) {
  .yearbook { --margin:5vw }
  .vista .landscape { width:max(115vw,92vh); top:-5vh; right:-7vh; translate:0 0 }
  .vista::after { background:linear-gradient(#081729b0,transparent 16%,transparent 31%,#081729d9 43%,var(--night) 55%) }
  header,footer { min-height:62px }
  .brand { font-size:11px; gap:6px }
  .back,.contents { gap:5px; font-size:12px }
  .scope { font-size:11px; letter-spacing:0 }
  nav button { padding:10px }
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
  :is(.lineup,.album,.playlist,.recap,.timeline) .landscape { filter:brightness(.38) }
  .bars { height:20vh }
}
@media(max-height:600px) {
  .vista .landscape { filter:brightness(.42) }
  .sleeve,.portrait { display:none }
  section { margin-block:auto }
  header,footer { min-height:52px }
}
@media(prefers-reduced-motion:no-preference) {
  section { animation:reveal .55s ease-out }
  .list button,.ranking li { animation:reveal .4s calc(var(--i)*70ms) backwards }
  .bars i { animation:rise .55s calc(var(--i)*38ms) backwards }
  @keyframes reveal { from { opacity:0; transform:translateY(14px) } }
  @keyframes rise { from { transform:scaleY(0) } }
}
</style>
