<script lang="ts">
  let { name }: { name: string } = $props();
</script>

<svg class="i" aria-hidden="true"><use href={`#i-${name}`} /></svg>
