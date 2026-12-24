<script lang="ts">
  import { splitMapRoom } from "../lib/format";

  let { map }: { map: string | null | undefined } = $props();
  let parts = $derived(splitMapRoom(map));
</script>

{parts.base}{#if parts.room}<span class="priv">{parts.room}</span>{/if}
