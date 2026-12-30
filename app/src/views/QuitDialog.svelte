<script lang="ts">
  import { onMount } from "svelte";
  import { api, type Snapshot } from "../lib/api";
  import { store } from "../lib/store.svelte";

  let { live, onclose }: { live: Snapshot | undefined; onclose: () => void } = $props();
  let dialog: HTMLDialogElement;
  const mic = $derived(live?.mic.kind === "running" ? `「${live.mic.name}」` : "普段のマイク");
  onMount(() => dialog.showModal());
</script>

<dialog bind:this={dialog} {onclose}>
  <div class="stack">
    <h2>終了すると、仮想マイクから声が出なくなります</h2>
    <p>Discordやゲームで話すには、入力デバイスを元に戻してください。</p>
    <ol>
      <li>Discordの「ユーザー設定」→「音声・ビデオ」を開く</li>
      <li>「入力デバイス」を{mic}に変える</li>
      <li>オフにしたノイズ抑制やエコー除去を、必要ならオンに戻す</li>
    </ol>
    <p class="quiet">窓を閉じるだけなら、トレイで動き続けるので戻す必要はありません。</p>
    <div class="row">
      <button class="danger" onclick={() => store.run(api.quit)}>終了する</button>
      <!-- svelte-ignore a11y_autofocus -->
      <button class="main" autofocus onclick={() => dialog.close()}>終了しない</button>
    </div>
  </div>
</dialog>

<style>
  ol { margin: 0; padding-left: 1.4rem; }
</style>
