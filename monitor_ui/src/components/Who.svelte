<script lang="ts">
  let { name, inline = false }: { name: string; inline?: boolean } = $props();
</script>

{#if inline}
  <span class="priv">{name}</span>
{:else}
  <b class="priv">{name}</b>
{/if}
