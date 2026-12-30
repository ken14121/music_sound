<script lang="ts">
  import { api, type AppEntry, type MusicBrowser, type Snapshot } from "../lib/api";
  import Fader from "../lib/Fader.svelte";
  import Meter from "../lib/Meter.svelte";
  import { store } from "../lib/store.svelte";
  import AppPicker from "./AppPicker.svelte";
  import CheckRecording from "./CheckRecording.svelte";

  let { live }: { live: Snapshot } = $props();
  const initial = $derived(store.initial);
  let picking = $state(false);
  let opening = $state(false);

  async function open(browser: MusicBrowser) {
    opening = true;
    await store.run(() => api.openMusicBrowser(browser));
    opening = false;
  }

  async function pick(app: AppEntry) {
    if (await store.run(() => api.selectApp(app))) picking = false;
  }
</script>

<div class="columns">
  <section class="panel">
    <Fader
      title="マイク"
      hint="友人に届く、あなたの声"
      value="micDb"
      mute="micMuted"
      max={24}
      level={live.micPeakDb}
      color="var(--voice)"
    />
    <Fader
      title="ブラウザ"
      hint={live.browserCapDb < -1
        ? `大きすぎるため、自動で${Math.round(-live.browserCapDb)}dB下げています`
        : "友人に届く音だけが変わります"}
      value="browserDb"
      mute="browserMuted"
      level={live.browserPeakDb}
      color={live.gateOpen ? "var(--air)" : "var(--quiet)"}
    />
    <Fader
      title="効果音(友人用)"
      hint="友人に届く効果音"
      value="sfxFriendsDb"
      mute="sfxFriendsMuted"
      level={live.sfxPeakDb}
      color="var(--air)"
    />
    <Fader
      title="効果音(自分用)"
      hint="自分のヘッドホンで聞く効果音"
      value="sfxSelfDb"
      mute="sfxSelfMuted"
    />
  </section>

  <div class="stack">
    <section class="panel stack">
      <h2>ブラウザの音</h2>
      {#if !live.browserSupported}
        <p class="note">
          このWindowsでは、ブラウザの音を取り込めません(必要:ビルド20348以上、現在:{live.osBuild})。声と効果音は使えます。
        </p>
      {:else}
        <p>音楽専用のブラウザを開き、その音だけを流します。普段のブラウザの音は混ざりません。</p>
        <div class="row">
          {#if initial?.chromeInstalled}
            <button class="main" disabled={opening} onclick={() => open("chrome")}>音楽用のChromeを開く</button>
          {/if}
          {#if initial?.edgeInstalled}
            <button class={{ main: !initial.chromeInstalled }} disabled={opening} onclick={() => open("edge")}>音楽用のEdgeを開く</button>
          {/if}
          {#if !initial?.chromeInstalled && !initial?.edgeInstalled}
            <p class="note">ChromeかEdgeを入れると使えます。</p>
          {/if}
        </div>
        <button class="plain" onclick={() => (picking = true)}>ほかのアプリの音を流す…</button>
      {/if}
    </section>

    <section class="panel stack">
      <h2>友人に届く音</h2>
      <Meter db={live.outPeakDb} label="友人に届く音の大きさ" color="var(--air)" />
      <CheckRecording {live} />
    </section>
  </div>
</div>

{#if picking}
  <AppPicker onpick={pick} onclose={() => (picking = false)} />
{/if}

<style>
  .columns { display: grid; grid-template-columns: minmax(0, 3fr) minmax(0, 2fr); gap: 1rem; align-items: start; }
  .plain { justify-self: start; padding-left: 0; }
  @media (max-width: 820px) { .columns { grid-template-columns: 1fr; } }
</style>
