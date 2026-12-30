<script lang="ts">
  import Meter from "./Meter.svelte";
  import { store } from "./store.svelte";
  import type { Mix } from "./api";

  type DbKey = "micDb" | "browserDb" | "sfxFriendsDb" | "sfxSelfDb";
  type MuteKey = "micMuted" | "browserMuted" | "sfxFriendsMuted" | "sfxSelfMuted";
  let {
    title,
    hint,
    value,
    mute,
    max = 12,
    level,
    color,
  }: {
    title: string;
    hint: string;
    value: DbKey;
    mute: MuteKey;
    max?: number;
    level?: number;
    color?: string;
  } = $props();

  const mix = $derived(store.mix as Mix);
  const text = $derived(`${mix[value] > 0 ? "+" : ""}${Math.round(mix[value])}dB`);
</script>

<div class={["fader", mix[mute] && "muted"]}>
  <div class="head">
    <h3>{title}</h3>
    <span class="number">{mix[mute] ? "ミュート" : text}</span>
  </div>
  <input
    type="range"
    min="-60"
    {max}
    step="1"
    value={mix[value]}
    aria-label="{title}の音量"
    aria-valuetext={text}
    oninput={(e) => store.setMix({ [value]: e.currentTarget.valueAsNumber }, false)}
    onchange={(e) => store.setMix({ [value]: e.currentTarget.valueAsNumber }, true)}
  />
  {#if level !== undefined}
    <Meter db={level} label="{title}の現在の大きさ" {color} />
  {/if}
  <div class="foot">
    <span class="quiet small">{hint}</span>
    <button aria-pressed={mix[mute]} onclick={() => store.setMix({ [mute]: !mix[mute] }, true)}>
      {mix[mute] ? "ミュートを解除" : "ミュート"}
    </button>
  </div>
</div>

<style>
  .fader { display: grid; gap: .5rem; padding-block: .9rem; border-top: 1px solid var(--line); }
  .fader:first-of-type { border-top: 0; padding-top: 0; }
  .head, .foot { display: flex; justify-content: space-between; align-items: center; gap: 1rem; }
  h3 { font-size: 1rem; }
  .muted .head span { color: var(--bad); }
  .foot button { padding-block: .15rem; font-size: .87rem; }
</style>
