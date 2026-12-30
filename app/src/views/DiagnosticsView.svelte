<script lang="ts">
  import type { Snapshot } from "../lib/api";
  import { store } from "../lib/store.svelte";

  let { live }: { live: Snapshot } = $props();
  const d = $derived(live.diagnostics);
  const ms = (value: number | null) => (value === null ? "-" : `${value.toFixed(1)}ms`);

  const rows = $derived<[string, string][]>([
    ["マイクの遅延(推定、VB-CABLEを除く)", ms(d.micLatencyMs)],
    ["ブラウザの遅延(推定、VB-CABLEを除く)", ms(d.browserLatencyMs)],
    ["バッファ残量(マイク / ブラウザ)", `${ms(d.micFillMs)} / ${ms(d.browserFillMs)}`],
    ["時計のずれの補正(マイク / ブラウザ)", `${d.micPpm.toFixed(0)} / ${d.browserPpm.toFixed(0)}ppm`],
    ["音切れ(マイク / ブラウザ / 出力)", `${d.micGaps} / ${d.browserGaps} / ${d.outputUnderruns}回`],
    ["出力がぎりぎりだった回数", `${d.outputNearMisses}回`],
    ["出力の最長の間隔", ms(d.outputLongestWaitMs)],
    ["つなぎ直し(マイク / ブラウザ)", `${d.micRestarts} / ${d.browserRestarts}回`],
    ["大きさ(声 / 音楽 / 友人に届く音)", [live.micLufs, live.browserLufs, live.outLufs].map((l) => (l < -70 ? "無音" : l.toFixed(0))).join(" / ") + " LUFS"],
    ["Windowsビルド / アプリ", `${live.osBuild} / ${store.initial?.version ?? ""}`],
  ]);
  const text = $derived([...rows.map(([k, v]) => `${k}: ${v}`), "", ...store.history].join("\n"));
</script>

<div class="stack">
  <section class="panel stack">
    <h2>音の状態</h2>
    <table>
      <tbody>{#each rows as [name, value] (name)}<tr><th scope="row">{name}</th><td class="number">{value}</td></tr>{/each}</tbody>
    </table>
    <p class="quiet small">10秒ごとの数値を、アプリのデータフォルダーの logs に記録しています。音声、サイト名、機器名は記録しません。</p>
  </section>
  <section class="panel stack">
    <h2>最近の出来事</h2>
    {#if store.history.length === 0}
      <p class="quiet">まだありません。</p>
    {:else}
      <ul>{#each store.history as line, index (index)}<li>{line}</li>{/each}</ul>
    {/if}
    <details>
      <summary>記録をコピー</summary>
      <textarea readonly rows="10" aria-label="診断の記録" onfocus={(e) => e.currentTarget.select()}>{text}</textarea>
    </details>
  </section>
  <p class="quiet small">
    このアプリは、ほかのアプリへの注入やゲームのメモリの読み書きをしません。それでも、アンチチートに検知されないとは言えません。各ゲームの規約を確かめてください。
  </p>
</div>

<style>
  table { border-collapse: collapse; }
  th { text-align: left; font-weight: 400; color: var(--quiet); }
  th, td { padding: .35rem 0; border-top: 1px solid var(--line); }
  td { text-align: right; }
  ul { margin: 0; padding-left: 1.2rem; user-select: text; }
  summary { cursor: pointer; }
</style>
