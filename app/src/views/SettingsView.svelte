<script lang="ts">
  import Alignment from "../lib/Alignment.svelte";
  import { api, type GlobalAction, type Mix, type MusicBrowser, type Snapshot } from "../lib/api";
  import DevicePicker from "../lib/DevicePicker.svelte";
  import ShortcutInput from "../lib/ShortcutInput.svelte";
  import { store } from "../lib/store.svelte";
  import VoiceMeasure from "../lib/VoiceMeasure.svelte";

  let { live }: { live: Snapshot } = $props();
  const mix = $derived(store.mix as Mix);
  let hotkeys = $state(new Map(store.initial?.settings.hotkeys));
  let lowLatency = $state(store.initial?.settings.lowLatency ?? false);
  let deleting = $state<MusicBrowser>();

  const actions: [GlobalAction, string][] = [
    ["toggleBrowser", "VCに流す ON/OFF"],
    ["panic", "緊急停止(ブラウザと効果音を止める)"],
    ["stopSfx", "効果音をすべて止める"],
    ["toggleMicMute", "マイクのミュート"],
  ];

  async function setHotkey(action: GlobalAction, key: string | null) {
    await store.run(async () => {
      const settings = await api.setGlobalHotkey(action, key);
      hotkeys = new Map(settings.hotkeys);
      if (store.initial) store.initial.settings.hotkeys = settings.hotkeys;
    });
  }

  async function setLowLatency() {
    if ((await store.run(() => api.setLowLatency(lowLatency))) && store.initial) {
      store.initial.settings.lowLatency = lowLatency;
    }
  }

  async function deleteProfile() {
    const browser = deleting;
    if (!browser) return;
    if (await store.run(() => api.deleteBrowserProfile(browser))) store.toast("専用ブラウザのデータを消しました");
    deleting = undefined;
  }
</script>

{#snippet slider(label: string, key: "duckingDepthDb" | "ceilingDb" | "loudnessCapLufs" | "browserBelowVoiceDb" | "sfxBelowVoiceDb", min: number, max: number, unit: string, hint: string)}
  <label class="field">
    <span>{label} <span class="number value">{Math.round(mix[key])}{unit}</span></span>
    <input
      type="range"
      {min}
      {max}
      step="1"
      value={mix[key]}
      oninput={(e) => store.setMix({ [key]: e.currentTarget.valueAsNumber }, false)}
      onchange={(e) => store.setMix({ [key]: e.currentTarget.valueAsNumber }, true)}
    />
    <small class="quiet">{hint}</small>
  </label>
{/snippet}

<div class="grid">
  <section class="panel stack">
    <h2>機器</h2>
    <DevicePicker />
    <button class="start" onclick={() => (store.setupOpen = true)}>初回設定をやり直す</button>
  </section>

  <section class="panel stack">
    <h2>ホットキー</h2>
    {#each actions as [action, label] (action)}
      <div class="field">
        <span>{label}</span>
        <ShortcutInput {label} value={hotkeys.get(action) ?? null} onchange={(key) => setHotkey(action, key)} />
      </div>
    {/each}
  </section>

  <section class="panel stack">
    <h2>友人に届く音量の上限</h2>
    <p class="quiet small">このアプリから出る音の上限です。Discordや友人側の音量までは変えられません。</p>
    {@render slider("音割れを防ぐ上限", "ceilingDb", -20, -1, "dBFS", "どんな音も、これを超えません")}
    {@render slider("音楽と効果音の大きさの上限", "loudnessCapLufs", -40, -10, " LUFS", "数字が小さいほど静かになります")}
    <h3>声の大きさ</h3>
    <VoiceMeasure {live} />
    {#if mix.voiceLufs !== null}
      {@render slider("音楽を声より小さくする", "browserBelowVoiceDb", 0, 30, "dB", "大きいほど、声が聞き取りやすくなります")}
      {@render slider("効果音を声より小さくする", "sfxBelowVoiceDb", 0, 30, "dB", "0なら、声と同じ大きさまで")}
    {/if}
  </section>

  <section class="panel stack">
    <h2>話している間の音楽</h2>
    <label class="check">
      <input type="checkbox" checked={mix.ducking} onchange={(e) => store.setMix({ ducking: e.currentTarget.checked }, true)} />
      自分が話すと、音楽を自動で小さくする
    </label>
    {#if mix.ducking}
      {@render slider("下げ幅", "duckingDepthDb", -40, 0, "dB", "声の大きさを測ると、反応が正確になります")}
    {/if}
    <h3>声と音楽の時間合わせ</h3>
    <Alignment {live} />
    <h3>遅延</h3>
    <label class="check">
      <input type="checkbox" bind:checked={lowLatency} onchange={setLowLatency} />
      遅延を優先する
    </label>
    <p class="quiet small">効果音が少し早く届きますが、PCが重いときに音が途切れやすくなります。途切れたらオフにしてください。</p>
  </section>

  <section class="panel stack">
    <h2>音楽用ブラウザのデータ</h2>
    <p class="quiet">普段のブラウザとは別に、ログイン情報や履歴が入っています。</p>
    <div class="row">
      <button onclick={() => (deleting = "chrome")}>Chromeの分を消す…</button>
      <button onclick={() => (deleting = "edge")}>Edgeの分を消す…</button>
    </div>
    {#if deleting}
      <p class="note">音楽用の{deleting === "chrome" ? "Chrome" : "Edge"}のログイン情報と履歴をすべて消します。元に戻せません。</p>
      <div class="row">
        <button class="danger" onclick={deleteProfile}>消す</button>
        <button onclick={() => (deleting = undefined)}>消さない</button>
      </div>
    {/if}
  </section>
</div>

<style>
  .grid { columns: 2 22rem; column-gap: 1rem; }
  section { break-inside: avoid; margin-bottom: 1rem; }
  h3 { font-size: 1rem; border-top: 1px solid var(--line); padding-top: .9rem; }
  .value { color: var(--ink); font-weight: 600; }
  .start { justify-self: start; }
</style>
