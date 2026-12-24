<script lang="ts">
  import { monitor } from "../lib/state.svelte";
  import Who from "./Who.svelte";

  let dialogEl: HTMLDialogElement | undefined = $state();

  $effect(() => {
    const req = monitor.askDialog;
    if (!dialogEl) return;
    if (req && !dialogEl.open) {
      dialogEl.returnValue = "";
      dialogEl.showModal();
    } else if (!req && dialogEl.open) {
      dialogEl.close();
    }
  });

  function handleClose() {
    const req = monitor.askDialog;
    if (!req || !dialogEl) return;
    req.resolve(dialogEl.returnValue === "ok");
  }
</script>

<dialog
  bind:this={dialogEl}
  id="askDialog"
  aria-labelledby="askTitle"
  aria-describedby="askText"
  onclose={handleClose}
>
  <form method="dialog">
    <h2 id="askTitle">{monitor.askDialog?.title ?? ""}</h2>
    <p id="askText">
      {#if monitor.askDialog}
        {#each monitor.askDialog.fragments as part, idx (idx)}
          {#if part.priv}
            <Who name={part.text} />
          {:else}
            {part.text}
          {/if}
        {/each}
      {/if}
    </p>
    <div class="ends">
      <button class="btn" value="cancel">Cancel</button>
      <button
        class={`btn ${monitor.askDialog?.danger ? "dan" : "pri"}`}
        value="ok"
        id="askOk"
      >
        {monitor.askDialog?.okLabel ?? "OK"}
      </button>
    </div>
  </form>
</dialog>
