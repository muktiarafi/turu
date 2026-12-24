<script lang="ts">
  import type { StateTone } from "../lib/types";

  let { kind, text }: { kind: StateTone; text: string } = $props();
</script>

<span class={`state ${kind}`}><i class="dot"></i><span>{text}</span></span>
