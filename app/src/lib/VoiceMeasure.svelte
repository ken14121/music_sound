<script lang="ts">
  import { onDestroy } from "svelte";
  import { api, type Snapshot } from "./api";
  import { store } from "./store.svelte";

  let { live }: { live: Snapshot } = $props();
  const m = $derived(live.measurement);
  const mix = $derived(store.mix);

  function apply(lufs: number, micDb?: number) {
    store.setMix(micDb === undefined ? { voiceLufs: lufs } : { voiceLufs: lufs, micDb }, true);
    void api.cancelMeasurement();
  }
  onDestroy(() => {
    if (live.measurement.kind.startsWith("voice")) void api.cancelMeasurement();
  });
</script>

<div class="stack">
  {#if m.kind === "voice"}
    <p>いつもの通話と同じように、10秒間話してください。</p>
    <progress value={m.progress} aria-label="声の測定"></progress>
  {:else if m.kind === "voiceDone"}
    <p>
      声の大きさは<span class="number">{m.lufs.toFixed(0)} LUFS</span>でした。
      {#if mix && Math.abs(m.recommendedMicDb - mix.micDb) >= 2}
        マイクの音量を<strong class="number">{m.recommendedMicDb > 0 ? "+" : ""}{m.recommendedMicDb}dB</strong>にすると、聞き取りやすい大きさになります。
        {#if m.recommendedMicDb >= 15}上げると部屋の雑音も大きくなるので、マイクに近づくか、マイク側の音量も確かめてください。{/if}
      {:else}
        今のマイクの音量で、ちょうどよい大きさです。
      {/if}
    </p>
    <div class="row">
      {#if mix && Math.abs(m.recommendedMicDb - mix.micDb) >= 2}
        <button class="main" onclick={() => apply(m.lufs, m.recommendedMicDb)}>この音量にする</button>
        <button onclick={() => apply(m.lufs)}>マイクの音量は変えない</button>
      {:else}
        <button class="main" onclick={() => apply(m.lufs)}>この結果を使う</button>
      {/if}
    </div>
  {:else}
    {#if m.kind === "failed"}<p class="note">{m.reason}</p>{/if}
    <p class="quiet">
      {mix?.voiceLufs == null
        ? "測ると、音楽や効果音が声より大きくなりすぎないように自動で抑えます。"
        : "測定済みです。マイクを変えたときは測り直してください。"}
    </p>
    <button disabled={live.mic.kind !== "running" || live.cable.kind !== "running"} onclick={() => store.run(api.measureVoice)}>
      {mix?.voiceLufs == null ? "声の大きさを測る" : "測り直す"}
    </button>
  {/if}
</div>

<style>
  button { justify-self: start; }
  progress { width: 100%; }
</style>
