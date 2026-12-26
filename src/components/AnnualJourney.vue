<!-- Copyright 2026 Atemukesu · SPDX-License-Identifier: GPL-3.0-only -->
<script setup lang="ts">
import { useId } from "vue";

defineProps<{ scene: "rail" | "city" | "studio" | "beacon" }>();
// Unique IDs keep both SVGs independently lit during a crossfade.
const id = useId();
const paint = (name: string) => "url(#" + id + name + ")";
const noise = (i: number) => Math.abs(Math.sin(i * 71.32) * 4579) % 1;
const buildings = Array.from({ length: 28 }, (_, i) => ({
  x: i * 45, height: 68 + Math.floor(noise(i) * 158), width: 32 + noise(i+31)*24,
}));
</script>

<template>
  <svg class="landscape" viewBox="0 0 1200 720" aria-hidden="true">
    <defs>
      <linearGradient :id="id+'sky'" x2="0" y2="1">
        <stop stop-color="#07142d"/>
        <stop offset=".36" :stop-color="scene === 'rail' ? '#805e87' : '#233962'"/>
        <stop offset=".66" :stop-color="scene === 'rail' ? '#ffbb87' : scene === 'beacon' ? '#46788e' : '#b7637e'"/>
        <stop offset=".665" stop-color="#36506b"/><stop offset="1" stop-color="#091729"/>
      </linearGradient>
      <linearGradient :id="id+'glass'" x2="0" y2="1">
        <stop stop-color="#ffe8ab"/><stop offset="1" stop-color="#e17d52"/>
      </linearGradient>
      <linearGradient :id="id+'beam'">
        <stop stop-color="#fff4c3" stop-opacity="0"/><stop offset="1" stop-color="#ffe7a2" stop-opacity=".65"/>
      </linearGradient>
      <radialGradient :id="id+'glow'">
        <stop stop-color="#ffda84" stop-opacity=".9"/><stop offset="1" stop-color="#fc9c52" stop-opacity="0"/>
      </radialGradient>
      <pattern :id="id+'windows'" width="36" height="51" patternUnits="userSpaceOnUse">
        <path fill="#ffc992" d="M2 3h6v7H2zM12 3h6v7h-6zM24 17h5v6h-5zM2 34h6v7H2z"/>
        <path fill="#88b9dd" d="M13 17h6v7h-6zM24 34h5v6h-5z"/>
      </pattern>
      <g :id="id+'car'">
        <rect width="172" height="54" rx="5" fill="#c95b43"/>
        <path d="M0 7H172V35H0Z" fill="#442e45"/>
        <path d="M0 43H172" stroke="#fabb80" stroke-width="3"/>
        <rect v-for="i in 7" :key="i" :x="i*22-12" y="11" width="17" height="19" rx="2" :fill="paint('glass')"/>
        <path d="M3 50H169V59H3Z" fill="#131933"/>
      </g>
    </defs>
    <path d="M0 0H1200V720H0Z" :fill="paint('sky')"/>
    <g fill="#fff5d5" class="stars">
      <circle v-for="i in 140" :key="i" :cx="420+780*noise(i)" :cy="430*noise(i+171)" :r=".5+noise(i+72)" :opacity=".15+noise(i+7)*.85"/>
    </g>
    <g v-if="scene !== 'rail'">
      <path d="M800 120a45 45 0 1 0 58 61 52 52 0 1 1-58-61" fill="#fff4d4"/>
      <path d="M1090 86l-120 66" stroke="#e9fbff" stroke-width="2" class="meteor"/>
    </g>
    <g v-if="scene !== 'studio'" class="shimmer">
      <rect v-for="i in 92" :key="i" :x="550+650*noise(i)" :y="482+noise(i+19)*169" :width="noise(i+29)*73" height="1.5" fill="#ffe7b8" :opacity="noise(i+15)*.5"/>
    </g>

    <g v-if="scene === 'rail'">
      <path d="M0 478V310L460 225 700 343 812 272 980 396 1100 308 1200 332V478Z" fill="#674762" opacity=".65"/>
      <path d="M0 478V395L620 337 815 433 937 383 1010 412 1200 345V478Z" fill="#3c3655"/>
      <g fill="#121f36">
        <path d="M0 425H1200V446H0Z"/>
        <path v-for="i in 9" :key="i" :transform="`translate(${i*145-120} 444)`" d="M-14 0H159V235H139V69C139-13 6-13 6 69V235H-14Z"/>
        <path d="M0 360L550 390 758 720H0ZM1200 358L1056 547 1000 720H1200Z"/>
      </g>
      <g stroke="#1a1a32" fill="none">
        <path d="M0 286Q800 355 1200 290 M0 310Q820 358 1200 305" stroke-width="2"/>
        <path d="M648 426V289M1090 426V293M628 310H668M1070 310H1110" stroke-width="6"/>
      </g>
      <g class="train">
        <use v-for="i in 4" :key="i" :href="'#'+id+'car'" :x="913-i*176" y="368"/>
        <path d="M913 368h75q23 0 37 30l8 19H913Z" fill="#d86243"/>
        <path d="M923 377h78l14 21h-92Z" :fill="paint('glass')"/>
        <path d="M913 417h118v8H913Z" fill="#171a31"/>
        <circle cx="1020" cy="409" r="5" fill="#fff4bb"/>
        <circle cx="1020" cy="409" r="42" :fill="paint('glow')"/>
      </g>
      <path d="M0 510L620 562 866 641 1200 537V720H0Z" fill="#081729"/>
    </g>

    <g v-if="scene === 'city' || scene === 'studio'">
      <g v-for="b in buildings" :key="b.x" :transform="`translate(${b.x} 478)`">
        <rect :y="-b.height-36" width="52" :height="b.height+36" fill="#443d61"/>
        <rect :y="-b.height" :width="b.width" :height="b.height" fill="#142543"/>
        <rect :y="6-b.height" :width="b.width-6" x="3" :height="b.height-6" :fill="paint('windows')" :opacity=".28+noise(b.x)*.65"/>
        <rect y="6" :width="b.width" height="55" :fill="paint('windows')" opacity=".2"/>
      </g>
      <path d="M940 478L975 254 986 121 997 254 1032 478H1010L986 320 962 478Z" fill="#16182f"/>
      <path d="M985 139L977 255 952 455 M987 139L995 255 1020 455 M965 339H1008M960 382H1014" fill="none" stroke="#f59062" stroke-width="3"/>
      <path d="M961 251h50l-6 14h-38Z" fill="#ffca89"/>
      <circle cx="986" cy="119" r="4" fill="#ff8359" class="stars"/>
      <path d="M0 478H1200" stroke="#feb780" stroke-width="3"/>
      <g v-if="scene === 'city'">
        <path d="M0 510Q545 601 704 484Q876 605 1078 484Q1148 544 1200 544" fill="none" stroke="#071831" stroke-width="6"/>
        <path d="M704 650V426M1078 650V426M0 580H1200" stroke="#071831" stroke-width="15"/>
        <path d="M0 570H1200" stroke="#ffbb83" stroke-width="4" stroke-dasharray="6 14" class="traffic"/>
      </g>
    </g>

    <g v-if="scene === 'studio'">
      <path d="M0 0H675V720H0ZM1060 0H1200V720H1060Z" fill="#201c32"/>
      <path d="M686 0V524H1053V0 M688 210H1053 M919 0V524" fill="none" stroke="#0e1529" stroke-width="15"/>
      <path d="M0 494H1200V720H0Z" fill="#4a2b38"/>
      <ellipse cx="998" cy="495" rx="365" ry="222" :fill="paint('glow')" opacity=".74"/>
      <path d="M1025 0V251" stroke="#18152a" stroke-width="6"/>
      <circle cx="1025" cy="310" r="167" :fill="paint('glow')"/>
      <circle cx="1025" cy="310" r="26" fill="#fff2bb"/>
      <path d="M941 309Q957 243 1025 243T1109 309Z" fill="#ac5236" stroke="#ffbe78" stroke-width="3"/>
      <g transform="translate(708 340)">
        <rect x="-8" y="-8" width="144" height="178" rx="5" fill="#8b4937"/>
        <path d="M0 0H127V160H0Z" fill="#201b28"/>
        <circle cx="64" cy="36" r="20" fill="#ad6748"/><circle cx="64" cy="36" r="12" fill="#161529"/>
        <circle cx="64" cy="105" r="46" fill="#48304a" stroke="#bd7750" stroke-width="4"/>
        <circle cx="64" cy="105" r="20" fill="#100f22"/>
      </g>
      <path d="M674 574H1100V620H674Z" fill="#3b1d25"/>
      <path d="M674 574L762 489H1101V574Z" fill="#bc7653"/>
      <g transform="translate(894 534) scale(1 .26)">
        <circle r="151" fill="#151428"/>
        <circle v-for="i in 10" :key="i" :r="52+i*9" fill="none" stroke="#403954" stroke-width="3"/>
        <circle r="48" fill="#de7547"/>
        <g class="vinyl"><circle cx="30" r="9" fill="#ffe1a0"/><path d="M-54 0L-130 63 -140 12Z" fill="#bbb5cf" opacity=".4"/></g>
      </g>
      <path d="M1064 500L1043 548 985 555" fill="none" stroke="#ebdbba" stroke-width="8"/>
      <circle cx="1064" cy="500" r="12" fill="#292239"/>
      <rect x="696" y="589" width="32" height="8" rx="2" fill="#ffad53"/>
    </g>

    <g v-if="scene === 'beacon'">
      <path d="M1200 372L1085 454 962 444 844 490 773 534 870 590 1200 654Z" fill="#08182c"/>
      <path d="M885 460L903 253H946L967 460Z" fill="#ffdeb1"/>
      <path d="M897 310H952L957 362H893Z" fill="#d36853"/>
      <path d="M921 460V254H946L967 460Z" fill="#292846" opacity=".45"/>
      <path d="M915 460V422Q926 407 937 422V460Z M921 275H931V295H921Z" fill="#14233e"/>
      <path d="M884 242H966V255H884ZM890 209L925 175 960 209Z" fill="#ec875b"/>
      <path d="M900 209H950V242H900Z" fill="#ffeab5"/>
      <path d="M924 216L325 139V355L924 234Z" :fill="paint('beam')" class="beam"/>
      <circle cx="925" cy="225" r="114" :fill="paint('glow')"/>
    </g>
  </svg>
</template>

<style scoped>
.landscape { position:absolute; inset:0; width:100%; height:100% }
@media (prefers-reduced-motion:no-preference) {
  .train { animation:cross 28s linear infinite }
  .traffic { animation:drive 2s linear infinite }
  .stars,.shimmer { animation:twinkle 4s ease-in-out infinite alternate }
  .vinyl { animation:rotate 3s linear infinite }
  .beam { transform-origin:925px 225px; animation:scan 7s ease-in-out infinite alternate }
  .meteor { animation:fall 9s linear infinite }
}
@keyframes cross { from { transform:translateX(-1170px) } to { transform:translateX(1030px) } }
.train { animation-delay:-13s }
@keyframes drive { to { stroke-dashoffset:-100 } }
@keyframes twinkle { to { opacity:.48 } }
@keyframes rotate { to { transform:rotate(360deg) } }
@keyframes scan { from { transform:rotate(-8deg) } to { transform:rotate(12deg) } }
@keyframes fall {
  0%,20%,100% { opacity:0 }
  8% { opacity:1 }
  20%,100% { transform:translate(-420px,231px) }
}
</style>
