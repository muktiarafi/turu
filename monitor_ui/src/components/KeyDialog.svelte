<script lang="ts">
  import { monitor } from "../lib/state.svelte";

  let dialogEl: HTMLDialogElement | undefined = $state();
  let draftKey = $state("");

  $effect(() => {
    if (!dialogEl) return;
    if (monitor.keyDialogOpen && !dialogEl.open) {
      draftKey = monitor.key;
      dialogEl.returnValue = "";
      dialogEl.showModal();
    } else if (!monitor.keyDialogOpen && dialogEl.open) {
      dialogEl.close();
    }
  });

  function handleClose() {
    if (!dialogEl) return;
    if (dialogEl.returnValue === "save") {
      monitor.setKey(draftKey);
    }
    draftKey = "";
    monitor.keyDialogOpen = false;
  }
</script>

<dialog
  bind:this={dialogEl}
  id="keyDialog"
  aria-labelledby="keyTitle"
  onclose={handleClose}
>
  <form method="dialog">
    <h2 id="keyTitle">Monitor key</h2>
    <p>
      Other devices need your monitor key to connect. Copy it in Turu under
      Options › Application › Monitor &amp; Control (Copy Link or Copy Key).
    </p>
    <input
      type="password"
      id="keyInput"
      bind:value={draftKey}
      autocomplete="off"
      aria-label="Monitor key"
      placeholder="Paste your monitor key"
    />
    <div class="ends">
      <button class="btn" value="cancel">Cancel</button>
      <button class="btn pri" value="save">Save key</button>
    </div>
  </form>
</dialog>
