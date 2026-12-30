<script lang="ts">
  import { onMount } from "svelte";
  import { api, onConfirmQuit, onFilesDropped } from "./lib/api";
  import { store } from "./lib/store.svelte";
  import DiagnosticsView from "./views/DiagnosticsView.svelte";
  import MixerView from "./views/MixerView.svelte";
  import NowPlaying from "./views/NowPlaying.svelte";
  import QuitDialog from "./views/QuitDialog.svelte";
  import SettingsView from "./views/SettingsView.svelte";
  import Setup from "./views/Setup.svelte";
  import SfxView from "./views/SfxView.svelte";

  const tabs = [
    ["mixer", "ミキサー"],
    ["sfx", "効果音"],
    ["settings", "設定"],
    ["diagnostics", "診断"],
  ] as const;
  let tab = $state<(typeof tabs)[number][0]>("mixer");
  let hovering = $state(false);
  let failed = $state("");

  onMount(async () => {
    try {
      await store.start();
      await onConfirmQuit(() => (store.quitOpen = true));
      await onFilesDropped(
        (over) => (hovering = over),
        async (paths) => {
          tab = "sfx";
          store.toast("効果音を追加しています…");
          await store.run(async () => store.receive(await api.addSfx(paths)));
        },
      );
    } catch (reason) {
      failed = String(reason);
    }
  });
</script>

{#if failed}
  <main class="failed"><h1>起動できませんでした</h1><p>{failed}</p></main>
{:else if store.live && store.initial && store.mix}
  {#if store.setupOpen}
    <Setup live={store.live} />
  {:else}
    <NowPlaying live={store.live} />
    <nav aria-label="画面の切り替え">
      {#each tabs as [id, name] (id)}
        <button aria-current={tab === id ? "page" : undefined} onclick={() => (tab = id)}>{name}</button>
      {/each}
      <button class="plain quit" onclick={() => (store.quitOpen = true)}>終了…</button>
    </nav>
    <main>
      {#if tab === "mixer"}<MixerView live={store.live} />
      {:else if tab === "sfx"}<SfxView live={store.live} />
      {:else if tab === "settings"}<SettingsView live={store.live} />
      {:else}<DiagnosticsView live={store.live} />{/if}
    </main>
  {/if}
{/if}

{#if store.quitOpen}
  <QuitDialog live={store.live} onclose={() => (store.quitOpen = false)} />
{/if}
{#if hovering}<div class="drop">ここに落とすと、効果音として追加します</div>{/if}

<div class="toasts" role="status">
  {#each store.toasts as toast (toast.key)}
    <div class={["toast", toast.important && "important"]}>
      <span>{toast.text}</span>
      <button class="plain small" onclick={() => store.dismiss(toast.key)}>閉じる</button>
    </div>
  {/each}
</div>

<style>
  nav { display: flex; gap: .3rem; padding: .6rem 1.5rem 0; }
  nav button { border-color: transparent; background: none; border-radius: 6px 6px 0 0; }
  nav button[aria-current] { font-weight: 600; box-shadow: inset 0 -3px var(--ink); }
  .quit { margin-left: auto; }
  main { padding: 1rem 1.5rem 5rem; }
  .failed { padding: 3rem; }
  .drop { position: fixed; inset: 1rem; display: grid; place-items: center; border: 3px dashed var(--focus); border-radius: 12px; background: color-mix(in srgb, var(--ground) 85%, transparent); font-size: 1.3rem; }
  .toasts { position: fixed; right: 1rem; bottom: 1rem; display: grid; gap: .5rem; width: min(28rem, calc(100vw - 2rem)); }
  .toast { display: flex; justify-content: space-between; align-items: start; gap: 1rem; padding: .7rem 1rem; border-radius: 8px; background: var(--ink); color: var(--ground); box-shadow: 0 4px 16px rgb(0 0 0 / .25); }
  .toast.important { background: var(--bad); }
  .toast span { overflow-wrap: anywhere; user-select: text; }
</style>
