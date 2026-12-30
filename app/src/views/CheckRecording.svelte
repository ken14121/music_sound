<script lang="ts">
  import { onDestroy } from "svelte";
  import { api, type Snapshot } from "../lib/api";
  import { store } from "../lib/store.svelte";

  let { live }: { live: Snapshot } = $props();
  // 画面を離れたら、聞いていなくても消す
  onDestroy(() => void api.clearRecording());
</script>

<div class="stack">
  {#if live.recording === "empty"}
    <button disabled={live.cable.kind !== "running"} onclick={() => store.run(api.startRecording)}>
      10秒録音して確かめる
    </button>
  {:else if live.recording === "recording"}
    <button disabled class="number">録音中… 残り{Math.max(0, 10 - live.recordingSeconds).toFixed(0)}秒</button>
  {:else if live.recording === "ready"}
    <div class="row">
      <button class="main" onclick={() => store.run(api.playRecording)}>録音を聞く</button>
      <button onclick={() => store.run(api.clearRecording)}>聞かずに消す</button>
    </div>
  {:else}
    <button onclick={() => store.run(api.clearRecording)}>再生を止めて消す</button>
  {/if}
  <p class="quiet small">
    録音はメモリだけに置き、聞き終わるか60秒たつと消えます。ファイルには保存しません。Discordを通した後の音とは異なります。
  </p>
</div>
