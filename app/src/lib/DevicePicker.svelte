<script lang="ts">
  import { onMount } from "svelte";
  import { api, type Device } from "./api";
  import { store } from "./store.svelte";

  let microphones = $state<Device[]>([]);
  let headphones = $state<Device[]>([]);
  let micId = $state(store.initial?.settings.micId ?? "");
  let headphoneId = $state(store.initial?.settings.headphoneId ?? "");

  async function reload() {
    await store.run(async () => {
      const devices = await api.listDevices();
      ({ microphones, headphones } = devices);
    });
  }

  async function save() {
    const saved = await store.run(() => api.setDevices(micId || null, headphoneId || null));
    if (saved && store.initial) {
      store.initial.settings.micId = micId || null;
      store.initial.settings.headphoneId = headphoneId || null;
    }
  }

  // 抜けている機器も、選んだままだと分かるように残す
  const missing = (id: string, list: Device[]) => id !== "" && !list.some((d) => d.id === id);
  onMount(reload);
</script>

<div class="stack">
  <label class="field">
    <span>マイク</span>
    <select bind:value={micId} onchange={save}>
      <option value="">Windowsの既定の通信用マイク</option>
      {#each microphones as d (d.id)}<option value={d.id}>{d.name}</option>{/each}
      {#if missing(micId, microphones)}<option value={micId}>(接続されていないマイク)</option>{/if}
    </select>
  </label>
  <label class="field">
    <span>自分のヘッドホン(効果音と録音の確認に使用)</span>
    <select bind:value={headphoneId} onchange={save}>
      <option value="">Windowsの既定の再生機器</option>
      {#each headphones as d (d.id)}<option value={d.id}>{d.name}</option>{/each}
      {#if missing(headphoneId, headphones)}<option value={headphoneId}>(接続されていない機器)</option>{/if}
    </select>
  </label>
  <button class="plain small" onclick={reload}>機器の一覧を更新</button>
</div>

<style>
  button { justify-self: start; padding-left: 0; }
</style>
