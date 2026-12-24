<script lang="ts">
  import { monitor } from "../lib/state.svelte";
  import Who from "./Who.svelte";

  let dialogEl: HTMLDialogElement | undefined = $state();
  let formEl: HTMLFormElement | undefined = $state();

  $effect(() => {
    const req = monitor.fillDialog;
    if (!dialogEl) return;
    if (req && !dialogEl.open) {
      dialogEl.returnValue = "";
      dialogEl.showModal();
      const firstInput = dialogEl.querySelector<HTMLInputElement>(
        "#fillFields input",
      );
      firstInput?.focus();
    } else if (!req && dialogEl.open) {
      dialogEl.close();
    }
  });

  function handleClose() {
    const req = monitor.fillDialog;
    if (!req || !dialogEl || !formEl) return;
    if (dialogEl.returnValue !== "ok") {
      req.resolve(null);
      return;
    }
    const values: Record<string, string | boolean> = {};
    for (const field of formEl.querySelectorAll<
      HTMLInputElement | HTMLSelectElement
    >("input, select")) {
      if (!field.name) continue;
      values[field.name] =
        field instanceof HTMLInputElement && field.type === "checkbox"
          ? field.checked
          : field.value.trim();
    }
    req.resolve(values);
  }

  function handleCancel() {
    dialogEl?.close("cancel");
  }
</script>

<dialog
  bind:this={dialogEl}
  id="fillDialog"
  aria-labelledby="fillTitle"
  aria-describedby="fillText"
  onclose={handleClose}
>
  <form bind:this={formEl} method="dialog">
    <h2 id="fillTitle">{monitor.fillDialog?.title ?? ""}</h2>
    <p id="fillText">
      {#if monitor.fillDialog}
        {#each monitor.fillDialog.fragments as part, idx (idx)}
          {#if part.priv}
            <Who name={part.text} />
          {:else}
            {part.text}
          {/if}
        {/each}
      {/if}
    </p>
    <div class="fields" id="fillFields">
      {#if monitor.fillDialog}
        {#each monitor.fillDialog.fields as field (field.name)}
          {#if field.type === "checkbox"}
            <label class={field.className ?? "tick"}>
              <input
                type="checkbox"
                name={field.name}
                checked={field.defaultValue === true}
              />
              <span>{field.label}</span>
            </label>
          {:else if field.type === "select"}
            <label class={field.className}>
              {field.label}
              <select
                name={field.name}
                value={typeof field.defaultValue === "string"
                  ? field.defaultValue
                  : (field.options?.[0]?.value ?? "")}
              >
                {#each field.options ?? [] as opt (opt.value)}
                  <option value={opt.value}>{opt.label}</option>
                {/each}
              </select>
            </label>
          {:else}
            <label class={field.className}>
              {field.label}
              <input
                type="text"
                name={field.name}
                class={field.priv ? "priv" : undefined}
                placeholder={field.placeholder}
                required={field.required}
                pattern={field.pattern}
                maxlength={field.maxLength}
                value={typeof field.defaultValue === "string"
                  ? field.defaultValue
                  : ""}
                autocomplete="off"
                autocapitalize="none"
                spellcheck="false"
              />
            </label>
          {/if}
        {/each}
      {/if}
    </div>
    <div class="ends">
      <button class="btn" type="button" id="fillCancel" onclick={handleCancel}>
        Cancel
      </button>
      <button class="btn pri" value="ok" id="fillOk">
        {monitor.fillDialog?.okLabel ?? "OK"}
      </button>
    </div>
  </form>
</dialog>
