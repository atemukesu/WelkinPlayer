<!-- Copyright 2026 Atemukesu · SPDX-License-Identifier: GPL-3.0-only -->
<script setup lang="ts">
import { useId } from "vue";

const id = useId();
const fill = (name: string) => "url(#" + id + name + ")";
const fraction = (i: number) => Math.abs(Math.sin(i * 157.3) * 4783) % 1;

// Displace each ridge at several scales, keeping the valley open around the sun.
function ridge(points: number[], seed: number) {
  const path = ["M0 720"];
  for (let x = 0; x < 1200; x += 3) {
    const k = x / 100;
    const i = Math.floor(k);
    const y = points[i] + (points[i + 1] - points[i]) * (k - i)
      + 6 * Math.sin(k * 5 + seed) + 3 * Math.sin(k * 14) + 5 * fraction(seed + x);
    path.push("L" + x + " " + y.toFixed(1));
  }
  return path.join(" ") + " H1200 V720Z";
}
const ranges = [
  ridge([265,295,240,270,321,280,357,315,370,405,353,300,259], 1),
  ridge([298,350,321,370,290,344,377,408,395,434,385,347,297], 2),
  ridge([386,370,340,395,360,383,414,430,450,497,429,399,359], 3),
];
</script>

<template>
  <svg class="landscape" aria-hidden="true" viewBox="0 0 1200 720" preserveAspectRatio="none">
    <defs>
      <clipPath :id="id+'shore'"><rect width="1200" height="482"/></clipPath>
      <linearGradient :id="id+'sky'" x2="0" y2="1">
        <stop stop-color="#0d1d39"/><stop offset=".34" stop-color="#4a6685"/>
        <stop offset=".57" stop-color="#f19575"/><stop offset=".67" stop-color="#ffcd93"/>
        <stop offset=".671" stop-color="#b77672"/><stop offset=".79" stop-color="#365471"/><stop offset="1" stop-color="#08182e"/>
      </linearGradient>
      <radialGradient :id="id+'light'">
        <stop stop-color="#ffecb4"/><stop offset=".42" stop-color="#ffba79" stop-opacity=".58"/><stop offset="1" stop-color="#ef7976" stop-opacity="0"/>
      </radialGradient>
      <path :id="id+'pine'" d="M0 0 -4 14 -2 13 -7 24 -4 23 -11 37 -6 35 -15 51 -9 49 -18 64 18 64 9 49 15 51 6 35 11 37 4 23 7 24 2 13 4 14Z"/>
    </defs>
    <path d="M0 0H1200V720H0Z" :fill="fill('sky')"/>
    <g fill="#fff4d5">
      <circle v-for="i in 95" :key="i" :cx="1200*fraction(i)" :cy="310*fraction(i+103)" :r=".4+fraction(i+30)" :opacity="fraction(i+62)"/>
    </g>
    <ellipse cx="893" cy="348" rx="420" ry="300" :fill="fill('light')"/>
    <circle class="sun" cx="893" cy="348" r="71" fill="#fff5ce"/>
    <g class="flock" fill="none" stroke="#202b43" stroke-width="2">
      <path d="M714 257q10 -2 15 7q3 -9 14 -12 M756 233q6 1 9 5q4 -7 10 -6 M790 261q5 0 8 5q2 -6 8 -7"/>
    </g>
    <g :clip-path="fill('shore')">
      <path v-for="(path,i) in ranges" :key="i" :d="path" :fill="['#896575','#464967','#233954'][i]" :opacity="[.48,.73,1][i]"/>
    </g>
    <g class="glimmer" fill="#ffe7ac">
      <rect v-for="i in 66" :key="i" :x="893+(fraction(i)-.65)*(38+i*1.7)" :y="483+i*2.1" :width="fraction(i+123)*64+3" :height="1+fraction(i+5)*2" :opacity=".85-i/85"/>
    </g>
    <g fill="#101f35" class="boat">
      <path d="M792 548h55l-10 7h-37z M820 545v-70h2v70z"/>
      <path d="M817 483v59h-29Q809 518 817 483 M825 503v39h20z" fill="#ffedc7"/>
      <path d="M790 560h55l-23 2zM800 567h32l-14 2z" opacity=".6"/>
    </g>
    <g fill="#0a192c">
      <path d="M0 425Q425 424 740 632L788 720H0ZM1200 462Q1050 555 966 633L900 720H1200Z"/>
      <use v-for="i in 95" :key="i" :href="'#'+id+'pine'" :transform="`translate(${1200-i*2.45} ${455+i*1.98-fraction(i)*96*(1-i/100)}) scale(${.6+fraction(i)*2*(1-i/100)})`"/>
    </g>
  </svg>
</template>

<style scoped>
.landscape { position:absolute; inset:0; width:100%; height:100%; pointer-events:none; transition:filter 1.1s }
@media (prefers-reduced-motion:no-preference) {
  .sun { transition:transform 1.2s ease-in-out }
  .flock { animation:glide 32s ease-in-out infinite alternate }
  .boat { animation:sail 26s ease-in-out infinite alternate }
  .glimmer { animation:ripple 3s ease-in-out infinite alternate }
}
.sun { transform:translateY(var(--sun-height,0px)) }
@keyframes sail { to { transform:translate(76px,4px) } }
@keyframes glide { to { transform:translate(165px,-60px) } }
@keyframes ripple { to { transform:translateX(9px); opacity:.6 } }
</style>
