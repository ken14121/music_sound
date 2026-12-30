<script lang="ts">
  import { onDestroy } from "svelte";
  import { api, type Snapshot } from "./api";
  import { store } from "./store.svelte";

  let { live }: { live: Snapshot } = $props();
  const m = $derived(live.measurement);
  const delay = $derived(store.mix?.browserDelayMs ?? 0);

  function apply(delayMs: number) {
    store.setMix({ browserDelayMs: Math.round(delayMs * 10) / 10 }, true);
    void api.cancelMeasurement();
  }
  onDestroy(() => {
    if (live.measurement.kind.startsWith("alignment")) void api.cancelMeasurement();
  });
</script>

<div class="stack">
  {#if m.kind === "alignment"}
    <p>専用ブラウザに開いたページで合図音を鳴らし、ヘッドホンの片側をマイクに近づけてください。</p>
    <div class="row">
      <span class="number">測れた回数:{Math.min(m.found, 5)} / 5</span>
      <button onclick={() => store.run(api.cancelMeasurement)}>やめる</button>
    </div>
  {:else if m.kind === "alignmentDone"}
    <p>音楽を<strong class="number">{m.delayMs.toFixed(0)}ミリ秒</strong>遅らせると、声とそろいます。</p>
    <div class="row">
      <button class="main" onclick={() => apply(m.delayMs)}>この値にする</button>
      <button onclick={() => store.run(api.cancelMeasurement)}>変えない</button>
    </div>
  {:else}
    {#if m.kind === "failed"}<p class="note">{m.reason}</p>{/if}
    <p class="quiet">
      曲に合わせて歌うときに、声と曲のずれを直します。会話だけなら不要です。
      {#if delay > 0}<span class="number">今は音楽を{delay.toFixed(0)}ミリ秒遅らせています。</span>{/if}
    </p>
    <div class="row">
      <button
        disabled={!live.browserSupported || live.mic.kind !== "running" || live.cable.kind !== "running"}
        onclick={() => store.run(api.measureAlignment)}
      >
        声と音楽のずれを測る
      </button>
      {#if delay > 0}<button onclick={() => apply(0)}>元に戻す(0ミリ秒)</button>{/if}
    </div>
  {/if}
</div>
