<!--
 Copyright 2026 Atemukesu
 SPDX-License-Identifier: GPL-3.0-only
-->
<script setup lang="ts">
import { computed, ref, onMounted, watch } from "vue";
import { ArrowLeft, ArrowRight, Play, RotateCcw, X } from "@lucide/vue";
import { useI18n } from "vue-i18n";
import { usePlayerStore, type Track } from "../stores/player";
import { profileKeyForTrack, useProfileStore } from "../stores/profile";
import AnnualOrbit from "../components/AnnualOrbit.vue";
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
const dialog = ref<HTMLDialogElement>();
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
onMounted(() => dialog.value?.showModal());
watch(pages, (next, prev) => {
  const index = next.indexOf(prev[step.value]);
  step.value = Math.max(0, index);
});

function move(delta: number) {
  step.value = Math.max(0, Math.min(pages.value.length - 1, step.value + delta));
}
function onKey(event: KeyboardEvent) {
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
  <dialog ref="dialog" class="story" :class="page" :aria-label="t('annual.title')"
    @cancel.prevent="emit('back')" @keydown.stop="onKey">
    <div class="scene" :key="page" aria-hidden="true">
      <template v-if="page === 'intro' || page === 'recap'">
        <AnnualOrbit class="orbit" />
        <AnnualOrbit class="echo" />
      </template>
      <svg v-else-if="['plays','repeat','album'].includes(page)" class="ripples" viewBox="-500 -500 1000 1000">
        <rect v-for="i in 25" :key="i" :x="-i*16" :y="-i*16" :width="i*32" :height="i*32"
          :rx="i*6" :transform="`rotate(${i*5})`" fill="none" stroke="currentColor" :stroke-width="i*.45"/>
      </svg>
      <div v-else-if="page === 'month'" class="sunset">
        <svg viewBox="0 0 1000 300" preserveAspectRatio="none">
          <path v-for="i in 18" :key="i" :transform="`translate(0 ${i*14})`" d="M-200 0 Q0 195 250 60 T720 65 T1200 40" fill="none" stroke="currentColor" stroke-width="6"/>
        </svg>
      </div>
      <div v-else-if="['artist','hearts'].includes(page)" class="flower">
        <i v-for="i in 16" :key="i" :style="{transform: 'rotate(' + i*22.5 + 'deg)'}"></i>
      </div>
      <template v-else>
        <div class="record"></div>
        <div class="record second"></div>
      </template>
    </div>

    <header>
      <div class="steps">
        <button v-for="(name, i) in pages" :key="name" :class="{ seen: i <= step }"
          :aria-label="(i + 1) + ' / ' + pages.length" :aria-current="i === step ? 'step' : undefined" @click="step = i"></button>
      </div>
      <div class="tools">
        <b>WELKIN <i>REWIND</i></b>
        <b class="ml-auto">{{ report.dated ? "2026" : t(report.collectionOnly ? "annual.collection" : "annual.all") }}</b>
        <button class="round" :aria-label="t('annual.close')" @click="emit('back')"><X :size="22"/></button>
      </div>
    </header>

    <main @touchstart.passive="touchStart" @touchend.passive="touchEnd" aria-live="polite">
      <section :key="page">
        <template v-if="page === 'intro'">
          <p v-if="profile.nickname" class="nickname">{{ profile.nickname }}</p>
          <h1>2026</h1>
          <h2>{{ t("annual.title") }}</h2>
          <p>{{ !library.size ? t(loading ? "library.loading" : "annual.empty") : t(report.dated ? "annual.intro" : "annual.archive") }}</p>
          <button v-if="library.size || !loading" class="pill" @click="library.size ? move(1) : emit('browse')">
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
          <button class="pill" @click="play(favorite)"><Play :size="18" />{{ t("annual.replay") }}</button>
        </template>
        <template v-else-if="page === 'recap' && favorite">
          <div class="ticket">
            <b>WELKIN REWIND / {{ report.dated ? "2026" : t("annual.all") }}</b>
            <h2>{{ profile.nickname || t("annual.recap") }}</h2>
            <p>{{ t("annual.summary", {plays:report.plays, tracks:report.tracks}) }}</p>
            <dl>
              <dt>{{ t("annual.favorite") }}</dt><dd>{{ favorite.title }}</dd>
              <template v-if="report.artist"><dt>{{ t("annual.artist") }}</dt><dd>{{ report.artist[0] }}</dd></template>
              <template v-if="report.records.length"><dt>{{ t("annual.record") }}</dt><dd>{{ report.records[0].title }}</dd></template>
            </dl>
            {{ t("annual.outro") }}
          </div>
          <button class="pill" @click="step = 0"><RotateCcw :size="18"/>{{ t("annual.again") }}</button>
        </template>
      </section>
    </main>
    <footer>
      <button class="round" :disabled="step === 0" :aria-label="t('annual.prev')" @click="move(-1)"><ArrowLeft/></button>
      <span>{{ pad(step + 1) }} / {{ pad(pages.length) }}</span>
      <button v-if="step + 1 < pages.length" class="round" :aria-label="t('annual.next')" @click="move(1)"><ArrowRight/></button>
      <button v-else class="round" :aria-label="t('annual.again')" :disabled="!step" @click="step = 0"><RotateCcw/></button>
    </footer>
  </dialog>
</template>

<style scoped>
.story {
  --paper:#241347; --ink:#fff8ec; --pop:#d9ff5d; --art:#a98bff;
  position:fixed; inset:0; width:100%; height:100%; max-width:none; max-height:none;
  margin:0; padding:max(10px,env(safe-area-inset-top)) 0 max(16px,env(safe-area-inset-bottom));
  color:var(--ink); background:var(--paper); overflow:hidden; isolation:isolate;
  transition:background .4s; font-weight:700;
}
.story[open] { display:grid; grid-template-rows:auto minmax(0,1fr) auto }
.timeline { --paper:#092d34; --pop:#caff64; --art:#16616b }
.repeat { --paper:#4526a6; --art:#6239c4; --pop:#ffec80 }
.companion { --paper:#fff3ca; --ink:#3d1947; --pop:#a71a56; --art:#ffd498 }
.lineup { --paper:#f8c8ee; --ink:#131528; --pop:#53218c; --art:#ed91c9 }
.album { --paper:#14204a; --art:#263875; --pop:#ffbb75 }
.hearts { --paper:#700d39; --art:#c92b63; --pop:#fff5ad }
.hearts .flower i { background:linear-gradient(var(--art),var(--paper)) }
.recap { --paper:#201142; --art:#7955d5 }
.hearts h1,.companion h1 { font-size:clamp(36px,8vmin,92px) }
.repeat h1 { font-size:min(20vw,20vh) }
.bars,.months { display:flex; margin:4vh auto; gap:clamp(3px,1vw,12px); max-width:680px }
.bars { height:28vh }
.bars button,.months span { flex:1; display:flex; align-items:center; justify-content:end; flex-direction:column; gap:12px; font:700 clamp(10px,2vw,16px) monospace }
.bars button:disabled { visibility:visible; opacity:.35; cursor:default }
.bars i { display:block; width:85%; background:#85ddcf; border-radius:50px; min-height:4px; transform-origin:bottom; animation:grow .7s calc(.04s * var(--i)) backwards }
.bars button[aria-pressed=true] i,.months .active { background:var(--pop); color:var(--paper) }
.detail { color:var(--pop); animation:enter .45s }
.detail p { color:var(--ink); margin-top:6px }
.months span { aspect-ratio:1; justify-content:center; border:1px solid; border-radius:50% }
.ranking { max-width:560px; margin:4vh auto 0 }
.ranking li { display:flex; align-items:center; gap:14px; padding:1.6vh 12px; border-bottom:1px solid; animation:enter .5s calc(.1s * var(--i)) backwards; font-size:14px }
.ranking strong { flex:1; min-width:0; text-align:left; font-size:clamp(18px,3vh,32px); line-height:1.2 }
.ranking li:first-child,.ranking b { color:var(--pop) }
.ticket { width:min(100%,440px); margin:auto; color:#231336; background:#fff5d6; border-radius:18px; padding:clamp(18px,4vh,40px); box-shadow:8px 8px 0 #fd815e; text-align:left }
.ticket b { font:900 13px monospace; letter-spacing:.14em }
.ticket h2 { margin-top:12px }
.ticket dl { border-block:2px dashed; margin:2vh 0; padding-bottom:2vh }
.ticket dt { font-size:12px; color:#744684; margin-top:1.5vh }
.ticket dd { font-size:clamp(18px,3vh,30px); font-weight:900 }
@keyframes grow { from { transform:scaleY(0) } }
.story::backdrop { background:#241347 }
.plays,.collection { --paper:#d9ff5d; --ink:#13152c; --pop:#331fa6; --art:#a6d634 }
.month { --paper:#ff9063; --ink:#371339; --pop:#371339; --art:#ac305d; background:linear-gradient(#ff886b,#ffbd76 55%,#ff7791) }
.artist { --paper:#311560; --ink:#fff9ec; --pop:#fcfa83; --art:#8838c5 }
.song { --paper:#ffbada; --ink:#260c32; --pop:#5e1591; --art:#fb78ab }
.playlist { --paper:#161129; --ink:#fff8ec; --pop:#d9ff5d; --art:#6445bb }
.scene { position:absolute; inset:0; overflow:hidden; pointer-events:none; z-index:-1; color:var(--art) }
.scene > * { position:absolute; aspect-ratio:1 }
.orbit,.echo { width:max(66vw,86vh); top:50%; right:-13%; translate:0 -50%; animation:spin 50s linear infinite }
.echo { top:95%; left:-28%; width:55vw; opacity:.22; animation-direction:reverse }
.scene::before { content:""; position:absolute; inset:0; z-index:1; background:linear-gradient(var(--paper),transparent 17%,transparent 84%,var(--paper)) }
.intro .scene::after { content:""; position:absolute; inset:0; background:linear-gradient(90deg,var(--paper),transparent 60%) }
.ripples { width:150vmax; top:50%; left:50%; translate:-50% -50%; animation:spin 90s linear infinite }
.sunset { width:100%; height:100%; background:radial-gradient(circle at 50% 79%,#fff59d 0 27vmin,transparent 27.2vmin) }
.sunset svg { position:absolute; bottom:-5%; width:130%; height:35%; animation:drift 8s ease-in-out infinite alternate }
.flower { width:106vmin; top:50%; left:50%; translate:-50% -50%; animation:spin 65s linear infinite }
.flower i { position:absolute; bottom:50%; left:44%; width:12%; height:51%; background:linear-gradient(var(--art),#421073); transform-origin:bottom; border-radius:100% }
.record { width:78vmin; border-radius:50%; right:-27vmin; top:-34vmin; background:repeating-radial-gradient(circle,var(--art) 0 4px,transparent 5px 12px); animation:float 6s ease-in-out infinite alternate }
.second { top:auto; bottom:-40vmin; left:-30vmin; animation-delay:-3s }
header,footer { width:min(92%,1100px); margin:auto }
.steps,.tools,footer,.pill,.list button { display:flex; align-items:center; gap:12px }
.steps { gap:5px }
.steps button { flex:1; padding:10px 0; opacity:.25 }
.steps button::before { content:""; display:block; background:currentColor; height:3px; border-radius:9px }
.steps .seen { opacity:1 }
.tools b,footer { font:900 clamp(11px,1.4vw,15px) monospace; letter-spacing:.07em }
.tools i,.list b { color:var(--pop) }
.round { border:1.5px solid; width:44px; height:44px; display:grid; place-items:center; border-radius:50%; background:var(--paper) }
button:disabled { visibility:hidden }
footer { justify-content:space-between }
.story :focus-visible { outline:3px solid currentColor; outline-offset:3px }
main { overflow:auto; display:flex; padding:16px 5%; overscroll-behavior:contain; touch-action:pan-y }
section { width:min(100%,900px); margin:auto; text-align:center; overflow-wrap:anywhere }
section > * { animation:enter .6s cubic-bezier(.22,1,.36,1) backwards }
section > :nth-child(2) { animation-delay:.1s }
section > :nth-child(3) { animation-delay:.18s }
section > :nth-child(4) { animation-delay:.25s }
h1 { font-size:clamp(48px,14vmin,165px); font-weight:1000; line-height:1.12; letter-spacing:-.055em; margin:.16em 0; color:var(--pop); text-wrap:balance }
h2 { font-size:clamp(21px,4vmin,46px); font-weight:900; line-height:1.2; text-wrap:balance }
p { font-size:clamp(16px,2.5vmin,26px); margin-top:16px }
.intro section { width:min(100%,1100px); text-align:left; padding-right:40% }
.intro h1 { font-size:min(17vw,25vh); line-height:1; margin:.05em 0 .1em -.04em; letter-spacing:-.04em }
.intro :is(h1,h2,p,small) { text-shadow:0 2px 12px var(--paper) }
.intro .nickname { margin-top:0; font-size:20px }
.intro small { display:block; margin-top:22px; font-weight:500; font-size:12px }
.pill { width:fit-content; background:var(--pop); color:var(--paper); padding:15px 26px; border-radius:48px; margin:clamp(18px,4vh,40px) auto 0; transition:scale .2s }
.pill:hover,.round:hover { scale:1.05 }
.intro .pill { margin-left:0 }
.plays h1 { font:900 min(20vw,28vh)/1 Arial,sans-serif; letter-spacing:-.035em }
.month h1 { font-size:min(14vw,18vh); letter-spacing:0 }
.artist h1,.song h1 { font-size:clamp(38px,9vmin,104px); margin-top:3vh }
.portrait,.sleeve { width:min(47vw,30vh); aspect-ratio:1; margin:4vh auto; object-fit:cover; box-shadow:0 14px 52px #16062c44 }
.portrait { border-radius:50%; border:6px solid var(--pop) }
.sleeve { position:relative; rotate:-7deg; translate:-16% 0; display:grid; place-items:center; font-size:12vmin; color:white; background:#80388d; box-shadow:6px 6px 0 var(--ink) }
.sleeve::before { content:""; position:absolute; inset:3%; border-radius:50%; z-index:-1; translate:45% 0; background:radial-gradient(circle,#23112f 4%,#ff765d 4% 23%,transparent 24%),repeating-radial-gradient(circle,#fff2 0 1px,transparent 1px 4px),conic-gradient(#111,#625482,#111 30% 60%,#625482,#111); animation:slideOut .85s .4s backwards,spin 7s linear infinite }
.sleeve::after { content:""; position:absolute; inset:0; z-index:-1; background:inherit }
@keyframes slideOut { from { translate:0 0 } }
.sleeve img,.tile img { width:100%; height:100%; object-fit:cover }
.list { margin:3vh auto 0; max-width:530px; padding:0 16px; background:#161129df; border-radius:16px }
.list button { width:100%; padding:clamp(5px,1vh,14px) 0; text-align:left; font-size:14px; animation:enter .55s calc(.1s * var(--i)) backwards }
.list button + button { border-top:1px solid #ffffff32 }
.list button:hover { color:var(--pop) }
.tile { width:clamp(34px,6vh,60px); aspect-ratio:1; display:grid; place-items:center }
@keyframes spin { to { rotate:360deg } }
@keyframes drift { to { translate:-20% 6% } }
@keyframes float { to { scale:1.25; translate:-4% 6% } }
@keyframes enter { from { opacity:0; transform:translateY(36px) scale(.94) } }
@media (max-aspect-ratio:1/1) {
  .orbit { width:92vw; top:23%; right:-26% }
  .echo { width:65vw; top:90%; left:-46% }
  .intro section { padding:24vh 0 0 }
  .intro h1 { font-size:22vw }
  .intro .scene::after { content:""; position:absolute; inset:0; background:linear-gradient(transparent 25%,var(--paper) 54%,transparent 120%) }
}
@media (prefers-reduced-motion:reduce) {
  .story,.story * { animation:none !important; transition:none }
}
</style>
