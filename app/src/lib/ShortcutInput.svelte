<script lang="ts">
  import { api } from "./api";
  import { shortcutFrom } from "./shortcut";
  import { store } from "./store.svelte";

  let {
    value,
    label,
    onchange,
  }: { value: string | null; label: string; onchange: (value: string | null) => void } = $props();

  let listening = $state(false);
  let stealsTyping = $state(false);

  $effect(() => {
    if (!value) {
      stealsTyping = false;
      return;
    }
    void api.checkShortcut(value).then((check) => (stealsTyping = check.stealsTyping));
  });

  // 登録済みのキーは画面に届かないので、入力を待つ間だけ登録を外す
  function start() {
    listening = true;
    void api.suspendHotkeys();
  }

  function stop() {
    if (!listening) return;
    listening = false;
    void api.resumeHotkeys();
  }

  async function press(event: KeyboardEvent) {
    if (!listening) return;
    if (event.code === "Tab") return stop();
    event.preventDefault();
    if (event.code === "Escape") return stop();
    const text = shortcutFrom(event);
    if (!text) return;
    if (await store.run(() => api.checkShortcut(text))) {
      stop();
      onchange(text);
    }
  }
</script>

<div class="row">
  <button
    class={["key", listening && "listening"]}
    aria-label="{label}のキー:{value ?? 'なし'}。押すと変更します"
    onclick={start}
    onkeydown={press}
    onblur={stop}
  >
    {listening ? "キーを押してください(Escで中止)" : (value ?? "割り当てなし")}
  </button>
  {#if value && !listening}
    <button class="plain small" onclick={() => onchange(null)}>外す</button>
  {/if}
</div>
{#if stealsTyping}
  <p class="note small">
    このキーは、アプリが動いている間ほかのアプリやゲームで使えなくなります。CtrlやAltとの組み合わせをお勧めします。
  </p>
{/if}

<style>
  .key { min-width: 10rem; }
  .listening { border-color: var(--focus); }
</style>
