<script lang="ts">
  import { api, type Snapshot } from "../lib/api";
  import DevicePicker from "../lib/DevicePicker.svelte";
  import { store } from "../lib/store.svelte";
  import VoiceMeasure from "../lib/VoiceMeasure.svelte";
  import CheckRecording from "./CheckRecording.svelte";

  let { live }: { live: Snapshot } = $props();
  const titles = ["使う前に", "機器", "仮想ケーブル", "Discordの設定", "声の大きさ", "確認"];
  let step = $state(0);
  let agreed = $state(false);

  const cable = $derived(live.cable.kind === "running");
  const blocked = $derived((step === 0 && !agreed) || (step === 2 && !cable));

  async function finish() {
    if (await store.run(api.finishSetup)) store.setupOpen = false;
  }
</script>

<main>
  <div class="panel stack">
    <p class="quiet number">初回設定 {step + 1} / {titles.length}</p>
    <h1>{titles[step]}</h1>

    {#if step === 0}
      <ul>
        <li>ヘッドホンを使ってください。スピーカーだと、友人の声や音楽がマイクに入ります。</li>
        <li>少人数の友人との私的な通話で使うためのアプリです。公開サーバーや配信では、ブラウザの音楽を流さないでください。音楽を流してよいかは、このアプリでは判断できません。</li>
        <li>終了すると、Discordなどに声が届かなくなります。戻し方は、終了するときに案内します。</li>
        <li>ほかのアプリへの注入はしませんが、ゲームのアンチチートに検知されないとは言えません。</li>
      </ul>
      {#if !live.browserSupported}
        <p class="note">このWindowsでは、ブラウザの音を取り込めません(必要:ビルド20348以上、現在:{live.osBuild})。声と効果音は使えます。</p>
      {/if}
      <label class="check"><input type="checkbox" bind:checked={agreed} />読みました</label>
    {:else if step === 1}
      <p>普段の通話で使っているマイクとヘッドホンを選びます。</p>
      <DevicePicker />
      {#if live.mic.kind === "failed"}<p class="note">{live.mic.reason}</p>{/if}
      {#if live.headphones.kind === "failed"}<p class="note">{live.headphones.reason}</p>{/if}
    {:else if step === 2}
      {#if cable}
        <p class="good">仮想ケーブルが見つかりました。</p>
      {:else}
        <p>声や音楽をDiscordに渡すには、VB-Audio社の「VB-CABLE」が必要です。このアプリには入っていません。</p>
        <ol>
          <li>公式サイトを開き、VB-CABLEをダウンロードします。</li>
          <li>展開して、中のセットアップを管理者として実行します。</li>
          <li>PCを再起動し、このアプリを開き直します。見つかると、自動で次へ進めるようになります。</li>
        </ol>
        <div class="row">
          <button class="main" onclick={() => store.run(() => api.openLink("vbCable"))}>公式サイトを開く</button>
          <button onclick={() => store.run(() => api.openLink("vbCableLicense"))}>ライセンスを読む</button>
        </div>
        <p class="quiet small">VB-CABLEは寄付型ソフトです。業務や組織で使う場合は、有償のライセンスが必要です。</p>
      {/if}
      <p class="note">
        導入すると、Windowsの既定の再生機器がCABLEに変わることがあります。音が聞こえなくなったら、Windowsの「設定」→「システム」→「サウンド」で元の機器に戻してください。
      </p>
    {:else if step === 3}
      <p>Discordの「ユーザー設定」→「音声・ビデオ」で、次のように変えます。このアプリからは変更しません。</p>
      <table>
        <tbody>
          <tr><th scope="row">入力デバイス</th><td>CABLE Output (VB-Audio Virtual Cable)</td></tr>
          <tr><th scope="row">ノイズ抑制(Krispを含む)</th><td>オフ</td></tr>
          <tr><th scope="row">エコー除去</th><td>オフ</td></tr>
          <tr><th scope="row">自動音量調整</th><td>オフ</td></tr>
          <tr><th scope="row">入力感度の自動調整</th><td>オフにし、しきい値を低めにする</td></tr>
        </tbody>
      </table>
      <p>プッシュトゥトークを使う場合、音楽もキーを押している間しか届きません。</p>
      <p>
        通話中に音楽が小さくなるときは、Windowsの「サウンド」の詳細設定にある「通信」タブで「何もしない」を選びます。
      </p>
    {:else if step === 4}
      <VoiceMeasure {live} />
    {:else}
      <p>10秒録音し、友人に届く音を自分で聞いてみてください。</p>
      <CheckRecording {live} />
      <p>
        音楽を流すには「音楽用のブラウザを開く」を押し、曲を再生してから「VCに流す」を押します。起動した直後は、必ず流れない状態です。
      </p>
    {/if}

    <div class="row foot">
      <button disabled={step === 0} onclick={() => step--}>戻る</button>
      {#if step < titles.length - 1}
        <button class="main" disabled={blocked} onclick={() => step++}>次へ</button>
      {:else}
        <button class="main" onclick={finish}>使い始める</button>
      {/if}
      {#if step > 0}<button class="plain end" onclick={finish}>設定を終えて閉じる</button>{/if}
    </div>
  </div>
</main>

<style>
  main { min-height: 100vh; display: grid; place-items: center; padding: 1.5rem; }
  .panel { width: min(42rem, 100%); padding: 2rem; }
  h1 { font-size: 1.5rem; }
  ul, ol { margin: 0; padding-left: 1.3rem; display: grid; gap: .5rem; }
  .good { color: var(--voice); font-weight: 600; }
  table { border-collapse: collapse; user-select: text; }
  th, td { text-align: left; padding: .4rem .8rem .4rem 0; border-top: 1px solid var(--line); }
  th { font-weight: 400; color: var(--quiet); }
  .foot { margin-top: .5rem; padding-top: 1rem; border-top: 1px solid var(--line); }
  .end { margin-left: auto; }
</style>
