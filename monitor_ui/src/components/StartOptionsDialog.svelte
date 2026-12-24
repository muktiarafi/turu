<script lang="ts">
  import { tick } from "svelte";
  import { nameOf } from "../lib/model";
  import {
    optionKey,
    parseWholeInt,
    plainLabel,
    scriptFileName,
  } from "../lib/scriptOptions";
  import { scriptOptions } from "../lib/scriptOptions.svelte";
  import { monitor } from "../lib/state.svelte";
  import Icon from "./Icon.svelte";
  import Who from "./Who.svelte";

  let dialogEl: HTMLDialogElement | undefined = $state();
  let bodyEl: HTMLDivElement | undefined = $state();

  let modal = $derived(scriptOptions.startModal);
  let bot = $derived(modal ? monitor.byId(modal.botId) : undefined);

  $effect(() => {
    const active = modal !== null;
    if (!dialogEl) return;
    if (active && !dialogEl.open) {
      dialogEl.showModal();
      void tick().then(() => {
        if (bodyEl) bodyEl.scrollTop = 0;
        const focusable = dialogEl?.querySelector<HTMLElement>(
          "#startOptionsForm input, #startOptionsForm select, #startOptionsForm .btn.pri",
        );
        (focusable ?? dialogEl)?.focus({ preventScroll: true });
      });
    } else if (!active && dialogEl.open) {
      dialogEl.close();
    }
  });

  let scriptName = $derived.by(() => {
    if (!modal) return "Script";
    return (
      modal.label ||
      scriptFileName(modal.opts.script) ||
      bot?.snapshot?.script.name ||
      "Script"
    );
  });

  let categoryRows = $derived.by(() => {
    if (!modal) return [];
    return modal.opts.categories
      .filter((c) => c.options.length > 0)
      .map((cat, ci) => ({
        name: cat.name,
        legend: plainLabel(cat.name),
        options: cat.options.map((opt, oi) => {
          const key = optionKey(cat.name, opt.name);
          const val = scriptOptions.modalValue(cat.name, opt);
          return {
            opt,
            key,
            id: `start-opt-${ci}-${oi}`,
            val,
            edited: modal.edits.has(key),
          };
        }),
      }));
  });
  let manyCategories = $derived(categoryRows.length > 1);
  let invalid = $derived(scriptOptions.modalInvalid);

  let statusText = $derived.by(() => {
    if (!modal) return "";
    if (modal.problem) return modal.problem;
    if (invalid) return "Enter a whole number.";
    if (modal.reset) return "Reset to defaults (not saved yet).";
    const saved = modal.opts.options === "saved";
    const file = modal.opts.file;
    if (saved) return file ? `Saved in ${file}.` : "Saved.";
    return file
      ? `Using defaults — not saved to ${file} yet.`
      : "Using defaults — not saved yet.";
  });

  function handleCancel(event: Event) {
    if (modal?.sending) {
      event.preventDefault();
    }
  }

  function handleClose() {
    scriptOptions.closeStartOptions(true);
  }

  function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    void scriptOptions.submitStartOptions();
  }
</script>

<dialog
  bind:this={dialogEl}
  id="startOptionsDialog"
  class="wide start-opts"
  data-section="scripts"
  aria-labelledby="startOptionsTitle"
  oncancel={handleCancel}
  onclose={handleClose}
>
  <header>
    <div>
      <h2 id="startOptionsTitle">Script Options</h2>
      <p id="startOptionsFor" class="quiet">
        {#if modal}
          {scriptName}{#if bot}{" on "}<Who name={nameOf(bot)} />{/if}
        {/if}
      </p>
    </div>
    <button
      type="button"
      class="btn sq"
      id="startOptionsClose"
      data-do="start-opts-close"
      aria-label="Close"
      disabled={modal?.sending ?? false}
      onclick={() => scriptOptions.closeStartOptions()}
    >
      <Icon name="x" />
    </button>
  </header>

  <form id="startOptionsForm" novalidate onsubmit={handleSubmit}>
    {#if modal}
      <div bind:this={bodyEl} class="start-opts-body">
        {#each categoryRows as cat (cat.name)}
          <fieldset>
            {#if manyCategories}
              <legend>{cat.legend}</legend>
            {/if}
            {#each cat.options as row (row.key)}
              <div
                class={row.edited ? "option edited" : "option"}
                data-key={row.key}
              >
                <label for={row.id}>
                  {row.opt.displayName || row.opt.name}
                  {#if row.opt.description}
                    <small>{row.opt.description}</small>
                  {/if}
                </label>

                {#if row.opt.kind === "bool"}
                  <input
                    type="checkbox"
                    role="switch"
                    class="switch"
                    id={row.id}
                    data-start-opt={row.key}
                    checked={Boolean(row.val)}
                    disabled={modal.sending}
                    onchange={(e) =>
                      scriptOptions.editStartOption(
                        row.key,
                        e.currentTarget.checked,
                      )}
                  />
                {:else if row.opt.kind === "int"}
                  <input
                    type="text"
                    inputmode="numeric"
                    id={row.id}
                    data-start-opt={row.key}
                    value={String(row.val ?? "")}
                    aria-invalid={parseWholeInt(row.val) == null
                      ? "true"
                      : undefined}
                    disabled={modal.sending}
                    oninput={(e) =>
                      scriptOptions.editStartOption(
                        row.key,
                        e.currentTarget.value,
                      )}
                    onchange={(e) =>
                      scriptOptions.editStartOption(
                        row.key,
                        e.currentTarget.value,
                      )}
                  />
                {:else if row.opt.kind === "choice"}
                  <select
                    id={row.id}
                    data-start-opt={row.key}
                    value={String(row.val ?? "")}
                    disabled={modal.sending}
                    onchange={(e) =>
                      scriptOptions.editStartOption(
                        row.key,
                        e.currentTarget.value,
                      )}
                  >
                    {#each row.opt.choices ?? [] as choice (choice)}
                      <option value={choice}>{plainLabel(choice)}</option>
                    {/each}
                  </select>
                {:else}
                  <input
                    type="text"
                    id={row.id}
                    data-start-opt={row.key}
                    value={String(row.val ?? "")}
                    autocomplete="off"
                    disabled={modal.sending}
                    oninput={(e) =>
                      scriptOptions.editStartOption(
                        row.key,
                        e.currentTarget.value,
                      )}
                    onchange={(e) =>
                      scriptOptions.editStartOption(
                        row.key,
                        e.currentTarget.value,
                      )}
                  />
                {/if}
              </div>
            {/each}
          </fieldset>
        {/each}
      </div>

      <p
        class={`said${modal.problem || invalid ? " bad" : ""}`}
        role="status"
      >
        {statusText}
      </p>

      <div class="ends">
        <button
          type="button"
          class="btn"
          data-do="start-opts-reset"
          disabled={modal.sending}
          onclick={() => scriptOptions.resetStartOptions()}
        >
          Reset to defaults
        </button>
        <button
          type="button"
          class="btn"
          data-do="start-opts-close"
          disabled={modal.sending}
          onclick={() => scriptOptions.closeStartOptions()}
        >
          Cancel
        </button>
        <button
          type="submit"
          class="btn pri"
          disabled={invalid || modal.sending}
          aria-busy={modal.sending ? "true" : undefined}
        >
          <span>Save &amp; Start</span>
        </button>
      </div>
    {/if}
  </form>
</dialog>
