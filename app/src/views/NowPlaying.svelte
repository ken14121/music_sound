<script lang="ts">
  import { api, type LinkState, type Snapshot, type Warning } from "../lib/api";
  import { store } from "../lib/store.svelte";

  let { live }: { live: Snapshot } = $props();

  const running = (link: LinkState) => link.kind === "running";
  const voiceReaches = $derived(running(live.cable) && running(live.mic) && !live.mix.micMuted);
  const canSend = $derived(running(live.browser));
  const sfxNames = $derived(live.playing.map((p) => p.name).join("、"));

  const voiceText = $derived.by(() => {
    if (live.cable.kind === "failed") return "届いていません(仮想ケーブルがありません)";
    if (live.mic.kind === "failed") return "届いていません(マイクがありません)";
    if (live.mix.micMuted) return "ミュート中";
    return live.sendingMic ? "話し声が届いています" : "静かです";
  });

  const browserText = $derived.by(() => {
    switch (live.browser.kind) {
      case "off":
        return "取り込む対象が選ばれていません";
      case "waiting":
        return "ブラウザが開いていません";
      case "connecting":
        return "接続しています";
      case "failed":
        return live.browser.reason;
      case "running":
        if (!live.gateOpen) return `流していません(${live.browser.name})`;
        return live.sendingBrowser
          ? `流れています(${live.browser.name})${live.ducking ? "・声に合わせて小さくしています" : ""}`
          : `ONですが、今は音が出ていません(${live.browser.name})`;
    }
  });

  function warningText(warning: Warning): string {
    switch (warning.kind) {
      case "mutedWhileSending":
        return "PCがミュートされています。あなたには聞こえませんが、友人には流れ続けています。";
      case "browserVolumeLowered":
        return warning.percent === 0
          ? "Windowsの音量ミキサーでブラウザがミュートされているため、友人にも届きません。"
          : `Windowsの音量ミキサーでブラウザが${warning.percent}%です。友人に届く音も小さくなっています。`;
      case "cableVolumeLowered":
        return `WindowsのCABLE Outputの音量が${warning.percent}%です。声も小さく届きます。100%に戻してください。`;
      case "discordInBrowser":
        return "取り込んでいるブラウザでDiscordを開いているようです。通話中だと友人の声が本人に返るので、閉じてください。";
      case "watchFailed":
        return `別のアプリの音が混ざっていないかを確認できません(${warning.reason})。`;
      case "hotkeysUnavailable":
        return `ほかのアプリが使っているため、効かないホットキーがあります:${warning.keys.join("、")}`;
    }
  }
</script>

<header class={{ onair: live.gateOpen }}>
  <div class="status" aria-live="polite">
    <h1>いまVCに流れているもの</h1>
    <dl>
      <dt>声</dt>
      <dd class={{ active: voiceReaches && live.sendingMic, bad: !voiceReaches }}>{voiceText}</dd>
      <dt>ブラウザ</dt>
      <dd class={{ air: live.gateOpen && canSend }}>{browserText}</dd>
      <dt>効果音</dt>
      <dd class={{ air: live.playing.length > 0 }}>{sfxNames || "鳴っていません"}</dd>
    </dl>
  </div>
  <div class="actions">
    <button
      class="gate"
      aria-pressed={live.gateOpen}
      disabled={!canSend && !live.gateOpen}
      onclick={() => store.run(() => api.setGate(!live.gateOpen))}
    >
      <strong>{live.gateOpen ? "VCに流すのを止める" : "VCに流す"}</strong>
      <small>{live.gateOpen ? "ブラウザの音が友人に届いています" : "ブラウザの音は友人に届いていません"}</small>
    </button>
    <button class="danger" onclick={() => store.run(api.panic)}>緊急停止</button>
  </div>
  {#if live.warnings.length > 0}
    <ul>
      {#each live.warnings as warning (warning.kind)}
        <li>{warningText(warning)}</li>
      {/each}
    </ul>
  {/if}
</header>

<style>
  header {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: .9rem 2rem;
    align-items: center;
    padding: 1.1rem 1.5rem;
    background: var(--panel);
    border-bottom: 1px solid var(--line);
    border-left: 8px solid var(--line);
  }
  /* 流している間は、窓の端まで色が付く */
  .onair { border-left-color: var(--air); }
  h1 { font-size: .87rem; font-weight: 600; color: var(--quiet); margin-bottom: .3rem; }
  dl { display: grid; grid-template-columns: auto 1fr; gap: .1rem 1rem; margin: 0; }
  dt { color: var(--quiet); }
  dd { margin: 0; overflow-wrap: anywhere; }
  .active { color: var(--voice); font-weight: 600; }
  .air { color: var(--air); font-weight: 600; }
  .bad { color: var(--bad); font-weight: 600; }
  .actions { display: grid; gap: .5rem; }
  .gate { display: grid; padding: .7rem 1.4rem; min-width: 17rem; border-width: 2px; }
  .gate strong { font-size: 1.15rem; }
  .gate[aria-pressed="true"] { background: var(--air); border-color: var(--air); color: var(--air-ink); }
  ul { grid-column: 1 / -1; margin: 0; padding: .6rem 1rem .6rem 2rem; border-radius: 6px; background: var(--well); color: var(--warn); }
</style>
