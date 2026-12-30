<script lang="ts">
  import { onMount } from "svelte";
  import { api, type Repeat, type Sfx, type StreamingUse } from "../lib/api";
  import ShortcutInput from "../lib/ShortcutInput.svelte";
  import { store } from "../lib/store.svelte";

  let {
    sfx,
    categories,
    onsaved,
    onremoved,
    onclose,
  }: {
    sfx: Sfx;
    categories: string[];
    onsaved: (sfx: Sfx) => void;
    onremoved: (id: string) => void;
    onclose: () => void;
  } = $props();

  // 保存を押すまで、一覧の内容は変えない
  // svelte-ignore state_referenced_locally
  let draft = $state<Sfx>(structuredClone($state.snapshot(sfx)));
  // svelte-ignore state_referenced_locally
  let tags = $state(sfx.tags.join(" "));
  let removing = $state(false);
  let dialog: HTMLDialogElement;

  const repeats: [Repeat, string][] = [
    ["restart", "最初から鳴らし直す"],
    ["overlap", "重ねて鳴らす"],
    ["stop", "止める"],
  ];
  const uses: [StreamingUse, string][] = [
    ["unknown", "不明(確認するまで使わない)"],
    ["allowed", "使える"],
    ["forbidden", "使えない"],
  ];

  onMount(() => dialog.showModal());

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const entry = { ...$state.snapshot(draft), tags: tags.split(/\s+/).filter(Boolean) };
    await store.run(async () => onsaved(await api.updateSfx(entry)));
  }

  async function remove() {
    if (await store.run(() => api.removeSfx(sfx.id))) onremoved(sfx.id);
  }
</script>

<dialog bind:this={dialog} {onclose}>
  {#if removing}
    <div class="stack">
      <h2>「{sfx.name}」を削除しますか?</h2>
      <p>一覧と権利の記録、アプリにコピーしたファイルを消します。元のファイルは残ります。</p>
      <div class="row">
        <button class="danger" onclick={remove}>削除する</button>
        <button onclick={() => (removing = false)}>削除しない</button>
      </div>
    </div>
  {:else}
    <form class="stack" onsubmit={save}>
      <h2>効果音の編集</h2>
      <label class="field"><span>名前</span><input type="text" required bind:value={draft.name} /></label>
      <div class="pair">
        <label class="field">
          <span>カテゴリ</span>
          <input type="text" list="categories" bind:value={draft.category} />
          <datalist id="categories">{#each categories as name (name)}<option value={name}></option>{/each}</datalist>
        </label>
        <label class="field"><span>タグ(空白で区切る)</span><input type="text" bind:value={tags} /></label>
      </div>
      <div class="field">
        <span>ホットキー</span>
        <ShortcutInput value={draft.hotkey} label={draft.name} onchange={(key) => (draft.hotkey = key)} />
      </div>
      <div class="pair">
        <label class="field">
          <span>鳴っている間にもう一度押したら</span>
          <select bind:value={draft.repeat}>
            {#each repeats as [value, text] (value)}<option {value}>{text}</option>{/each}
          </select>
        </label>
        <label class="field">
          <span>音量の調整 <span class="number">{draft.gainDb > 0 ? "+" : ""}{draft.gainDb}dB</span></span>
          <input type="range" min="-24" max="12" step="1" bind:value={draft.gainDb} />
        </label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={draft.normalize} />ほかの効果音と大きさをそろえる</label>

      <h3>音源の権利</h3>
      <div class="pair">
        <label class="field"><span>入手元のURL</span><input type="text" bind:value={draft.rights.sourceUrl} /></label>
        <label class="field"><span>作者</span><input type="text" bind:value={draft.rights.author} /></label>
        <label class="field">
          <span>ライセンス</span>
          <input type="text" list="licenses" bind:value={draft.rights.license} />
          <datalist id="licenses">
            {#each ["CC0", "CC BY 4.0", "サイト独自の規約", "自作", "購入", "不明"] as name (name)}<option value={name}></option>{/each}
          </datalist>
        </label>
        <label class="field"><span>入手日</span><input type="date" bind:value={draft.rights.acquiredOn} /></label>
      </div>
      <label class="field"><span>クレジット表記</span><input type="text" bind:value={draft.rights.credit} /></label>
      <label class="field">
        <span>配信での使用</span>
        <select bind:value={draft.rights.streaming}>
          {#each uses as [value, text] (value)}<option {value}>{text}</option>{/each}
        </select>
      </label>
      <label class="field"><span>メモ(規約を確認した日など)</span><textarea rows="2" bind:value={draft.rights.memo}></textarea></label>

      <div class="row">
        <button class="main">保存</button>
        <button type="button" onclick={() => dialog.close()}>保存せずに閉じる</button>
        <button type="button" class="danger end" onclick={() => (removing = true)}>削除…</button>
      </div>
    </form>
  {/if}
</dialog>

<style>
  .pair { display: grid; grid-template-columns: 1fr 1fr; gap: 1rem; align-items: end; }
  h3 { font-size: 1rem; border-top: 1px solid var(--line); padding-top: .9rem; }
  .end { margin-left: auto; }
</style>
