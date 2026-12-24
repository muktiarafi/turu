<script lang="ts">
  let {
    share,
    kind = "ok",
    label = "",
  }: {
    share: number;
    kind?: "ok" | "act" | "warn" | "bad";
    label?: string;
  } = $props();

  let width = $derived(
    Math.max(0, Math.min(100, (Number.isFinite(share) ? share : 0) * 100)).toFixed(1),
  );
</script>

<svg
  class={`bar ${kind}`}
  viewBox="0 0 100 8"
  preserveAspectRatio="none"
  role={label ? "img" : undefined}
  aria-label={label || undefined}
  aria-hidden={label ? undefined : "true"}
>
  <rect {width} height="8" />
</svg>
