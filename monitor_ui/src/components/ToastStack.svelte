<script lang="ts">
  import { monitor } from "../lib/state.svelte";
  import Who from "./Who.svelte";
</script>

<div class="toasts" id="toasts" role="status" aria-live="polite">
  {#each monitor.toasts as item (item.id)}
    <div class={`toast ${item.bad ? "bad" : "ok"}`}>
      <i class="dot"></i>
      <span>
        {#if item.name}
          <Who name={item.name} />{" "}
        {/if}
        {item.text}
      </span>
    </div>
  {/each}
</div>
