<script lang="ts">
  let { db, label, color = "var(--ink)" }: { db: number; label: string; color?: string } = $props();
  // -60dBから0dBまでを、端から端までで表す
  const width = $derived(Math.max(0, Math.min(1, (db + 60) / 60)));
</script>

<div
  class="meter"
  role="meter"
  aria-label={label}
  aria-valuemin={-60}
  aria-valuemax={0}
  aria-valuenow={Math.round(Math.max(-60, db))}
>
  <div style:transform="scaleX({width})" style:background={color}></div>
</div>

<style>
  .meter { height: 6px; border-radius: 3px; background: var(--well); overflow: hidden; }
  .meter div { height: 100%; transform-origin: left; }
</style>
