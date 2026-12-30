<script lang="ts">
  import { onMount } from "svelte";
  import { api, type AppClass, type AppEntry } from "../lib/api";
  import { store } from "../lib/store.svelte";

  let { onpick, onclose }: { onpick: (app: AppEntry) => void; onclose: () => void } = $props();

  let dialog: HTMLDialogElement;
  let apps = $state<AppEntry[]>();
  let chosen = $state<AppEntry>();

  const usual = $derived(apps?.filter((a) => a.class === "browser" || a.class === "music") ?? []);
  const unknown = $derived(apps?.filter((a) => a.class === "unknown") ?? []);
  const refused = $derived(apps?.filter((a) => !["browser", "music", "unknown"].includes(a.class)) ?? []);

  const reasons: Partial<Record<AppClass, string>> = {
    voiceChat: "友人の声が本人に返るため",
    blockedByUser: "あなたが選べないようにしたため",
    itself: "このアプリ自身のため",
  };

  async function reload() {
    await store.run(async () => (apps = await api.listApps()));
  }

  async function block(app: AppEntry, blocked: boolean) {
    await store.run(() => api.setAppBlocked(app.exe, blocked));
    await reload();
  }

  onMount(() => {
    dialog.showModal();
    void reload();
  });
</script>

{#snippet choice(app: AppEntry)}
  <li>
    <span class="name">{app.exe}<small class="quiet">{app.active ? " 再生中" : ""}</small></span>
    {#if app.class === "unknown"}
      <button class="plain small" onclick={() => block(app, true)}>選べないようにする</button>
    {/if}
    <button disabled={!app.selectable} onclick={() => (chosen = app)}>選ぶ</button>
  </li>
{/snippet}

<dialog bind:this={dialog} {onclose}>
  {#if chosen}
    <div class="stack">
      <h2>{chosen.exe} の音を流しますか?</h2>
      {#if chosen.class === "browser"}
        <p class="note">
          このブラウザの<strong>すべてのタブ</strong>の音が流れます。Web版のDiscordや通話を開いていると、友人の声が本人に返ります。通知音も届きます。
        </p>
      {:else if chosen.class === "unknown"}
        <p class="note">
          どんなアプリか判別できません。ゲームや通話アプリの場合、友人の声が本人に返ることがあります。
        </p>
      {:else}
        <p>このアプリの音がすべて流れます。</p>
      {/if}
      <p class="quiet">選んでも、「VCに流す」を押すまでは届きません。アプリを終了すると、選び直しが必要です。</p>
      <div class="row">
        <button class="main" onclick={() => chosen && onpick(chosen)}>このアプリにする</button>
        <button onclick={() => (chosen = undefined)}>一覧に戻る</button>
      </div>
    </div>
  {:else}
    <div class="stack">
      <h2>音を流すアプリを選ぶ</h2>
      {#if !apps}
        <p class="quiet">調べています…</p>
      {:else}
        {#if usual.length > 0}
          <ul>{#each usual as app (app.pid)}{@render choice(app)}{/each}</ul>
        {:else}
          <p class="quiet">ブラウザや音楽アプリが見つかりません。音を鳴らしてから「更新」を押してください。</p>
        {/if}
        {#if unknown.length > 0}
          <details>
            <summary>判別できないアプリ({unknown.length})</summary>
            <ul>{#each unknown as app (app.pid)}{@render choice(app)}{/each}</ul>
          </details>
        {/if}
        {#if refused.length > 0}
          <details>
            <summary>選べないアプリ({refused.length})</summary>
            <ul>
              {#each refused as app (app.pid)}
                <li class="quiet">
                  <span class="name">{app.exe}<small> {reasons[app.class]}</small></span>
                  {#if app.class === "blockedByUser"}
                    <button class="plain small" onclick={() => block(app, false)}>選べるように戻す</button>
                  {/if}
                </li>
              {/each}
            </ul>
          </details>
        {/if}
      {/if}
      <div class="row">
        <button onclick={reload}>更新</button>
        <button onclick={() => dialog.close()}>閉じる</button>
      </div>
    </div>
  {/if}
</dialog>

<style>
  ul { list-style: none; margin: 0; padding: 0; }
  li { display: flex; gap: .6rem; align-items: center; padding: .4rem 0; border-top: 1px solid var(--line); }
  .name { flex: 1; overflow-wrap: anywhere; }
  summary { cursor: pointer; padding-block: .3rem; }
</style>
