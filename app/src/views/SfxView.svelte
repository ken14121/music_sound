<script lang="ts">
  import { api, type Sfx, type Snapshot } from "../lib/api";
  import { store } from "../lib/store.svelte";
  import SfxEditor from "./SfxEditor.svelte";

  let { live }: { live: Snapshot } = $props();

  let search = $state("");
  let category = $state("");
  let editing = $state<Sfx>();
  let adding = $state(false);
  let creditsOpen = $state(false);

  const categories = $derived([...new Set(store.sfx.map((s) => s.category).filter(Boolean))].sort());
  const shown = $derived.by(() => {
    const words = search.toLowerCase().split(/\s+/).filter(Boolean);
    return store.sfx.filter((s) => {
      const text = [s.name, s.category, ...s.tags].join(" ").toLowerCase();
      return (!category || s.category === category) && words.every((w) => text.includes(w));
    });
  });
  const playing = $derived(new Set(live.playing.map((p) => p.id)));
  const credits = $derived(store.sfx.map((s) => s.rights.credit.trim()).filter(Boolean).join("\n"));

  async function add() {
    adding = true;
    await store.run(async () => store.receive(await api.pickSfx()));
    adding = false;
  }

  function saved(entry: Sfx) {
    store.sfx = store.sfx.map((s) => (s.id === entry.id ? entry : s));
    editing = undefined;
  }

  function removed(id: string) {
    store.sfx = store.sfx.filter((s) => s.id !== id);
    editing = undefined;
  }

  const length = (seconds: number) =>
    seconds < 60
      ? `${seconds.toFixed(1)}秒`
      : `${Math.floor(seconds / 60)}分${Math.round(seconds % 60)}秒`;
</script>

<div class="stack">
  <div class="row">
    <button class="main" disabled={adding} onclick={add}>{adding ? "追加しています…" : "ファイルを追加"}</button>
    <button onclick={() => store.run(api.stopSfx)} disabled={live.playing.length === 0}>すべて止める</button>
    {#if credits}
      <button onclick={() => (creditsOpen = !creditsOpen)}>クレジット表記の一覧</button>
    {/if}
    <input class="search" type="search" placeholder="名前、カテゴリ、タグで探す" aria-label="効果音を探す" bind:value={search} />
    {#if categories.length > 0}
      <select class="category" aria-label="カテゴリで絞り込む" bind:value={category}>
        <option value="">すべてのカテゴリ</option>
        {#each categories as name (name)}<option>{name}</option>{/each}
      </select>
    {/if}
  </div>

  {#if creditsOpen}
    <label class="field">
      <span>選択してコピーできます</span>
      <textarea readonly rows="4" onfocus={(e) => e.currentTarget.select()}>{credits}</textarea>
    </label>
  {/if}

  {#if store.sfx.length === 0}
    <div class="panel stack empty">
      <h2>効果音がまだありません</h2>
      <p>WAV、MP3、FLAC、OGGのファイルを、この窓にドラッグ&ドロップしてください。ファイルはアプリのフォルダーにコピーし、元のファイルは変えません。</p>
      <p class="quiet">このアプリには音源が入っていません。利用条件を確かめた音源を使ってください。</p>
    </div>
  {:else if shown.length === 0}
    <p class="quiet">見つかりませんでした。</p>
  {:else}
    <ul>
      {#each shown as sfx (sfx.id)}
        <li class={{ playing: playing.has(sfx.id) }}>
          <button class="play" aria-label="{sfx.name}を鳴らす" onclick={() => store.run(() => api.playSfx(sfx.id))}>
            <strong>{sfx.name}</strong>
            <span class="quiet small number">
              {[sfx.category, length(sfx.seconds)].filter(Boolean).join("・")}
            </span>
          </button>
          <span class="key number">{sfx.hotkey ?? ""}</span>
          <button class="plain small" onclick={() => (editing = sfx)}>編集<span class="sr"> {sfx.name}</span></button>
        </li>
      {/each}
    </ul>
    <p class="quiet small">押すと友人にも聞こえます。もう一度押したときの動作は「編集」で変えられます。</p>
  {/if}
</div>

{#if editing}
  <SfxEditor sfx={editing} {categories} onsaved={saved} onremoved={removed} onclose={() => (editing = undefined)} />
{/if}

<style>
  .search { flex: 1; min-width: 12rem; }
  .category { width: auto; }
  .empty { padding-block: 2.5rem; }
  ul { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(20rem, 1fr)); gap: .6rem; }
  li { display: flex; align-items: center; background: var(--panel); border: 1px solid var(--line); border-radius: 8px; padding-right: .4rem; }
  li.playing { border-color: var(--air); }
  .playing strong { color: var(--air); }
  .play { flex: 1; min-width: 0; display: grid; text-align: left; border: 0; background: none; padding: .6rem .9rem; }
  .play strong { overflow: hidden; text-overflow: ellipsis; }
  .key { color: var(--quiet); font-size: .87rem; }
  .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
</style>
