<script lang="ts">
  import { untrack } from "svelte";
  import { plural } from "../../lib/format";
  import { scriptRuns } from "../../lib/model";
  import {
    optionKey,
    parseWholeInt,
    plainLabel,
  } from "../../lib/scriptOptions";
  import { scriptOptions } from "../../lib/scriptOptions.svelte";
  import { monitor } from "../../lib/state.svelte";
  import type { BotEntry } from "../../lib/types";

  let { bot }: { bot: BotEntry } = $props();

  let botId = $derived(bot.id);
  let botOnline = $derived(bot.online);
  let scriptKey = $derived(
    bot.snapshot?.script.path ?? bot.snapshot?.script.name ?? null,
  );

  // Abort in-flight fetch on bot switch, offline, script change, or unmount.
  $effect(() => {
    const id = botId;
    const online = botOnline;
    const script = scriptKey;
    void id;
    void online;
    void script;
    return () => {
      scriptOptions.abortSync();
    };
  });

  // Reactively re-sync when replaced(id) resets `of` or aborts an in-flight read, or when Discard clears edits after a remote script change.
  $effect(() => {
    const id = botId;
    const online = botOnline;
    const script = scriptKey;
    const loadedOf = scriptOptions.of;
    const editSize = scriptOptions.edits.size;
    void scriptOptions.replaceTick;
    if (!online) return;
    if (
      loadedOf?.id !== id ||
      (loadedOf.script !== script && editSize === 0)
    ) {
      untrack(() => scriptOptions.sync(bot));
    }
  });

  let locked = $derived(Boolean(monitor.readOnlyOf(bot)));
  let loaded = $derived(scriptOptions.of?.id === bot.id);
  let opts = $derived(loaded ? scriptOptions.options : null);
  let categoryRows = $derived.by(() => {
    if (!opts) return [];
    return opts.categories.map((cat, ci) => ({
      name: cat.name,
      legend: plainLabel(cat.name),
      options: cat.options.map((opt, oi) => {
        const key = optionKey(cat.name, opt.name);
        const val = scriptOptions.inlineValue(cat.name, opt);
        return {
          opt,
          key,
          id: `option-${ci}-${oi}`,
          val,
          edited: scriptOptions.edits.has(key),
        };
      }),
    }));
  });
  let manyCategories = $derived(categoryRows.length > 1);
  let editCount = $derived(scriptOptions.edits.size);
  let invalid = $derived(scriptOptions.invalid);

  let footNote = $derived.by(() => {
    if (invalid) return "Enter a whole number.";
    if (editCount > 0) return plural(editCount, "unsaved change");
    if (scriptRuns(bot)) {
      return "Most scripts only read these options when they start.";
    }
    return "";
  });

  function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    void scriptOptions.save();
  }
</script>

{#if !bot.online}
  <p class="quiet">
    Script Options are only available while the bot is online.
  </p>
{:else if !loaded}
  <div class="waiting" role="status" aria-label="Loading Script Options">
    <i></i><i></i><i></i>
  </div>
{:else if !opts}
  <p class="quiet">Couldn't load Script Options: {scriptOptions.problem}</p>
  <button
    type="button"
    class="btn"
    data-do="options-again"
    onclick={() => scriptOptions.again(bot)}
  >
    Try again
  </button>
{:else if opts.options === "none"}
  <p class="quiet">
    {opts.script
      ? "This script has no configurable options."
      : "Load a script to view its options here."}
  </p>
{:else}
  <p class="quiet">
    {#if opts.options === "saved"}
      {opts.file ? `Saved in ${opts.file}.` : "Saved."}
    {:else}
      {opts.file
        ? `Using defaults — not saved to ${opts.file} yet.`
        : "Using defaults — not saved yet."}
    {/if}
  </p>
  <form id="options" novalidate onsubmit={handleSubmit}>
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
                data-option={row.key}
                checked={Boolean(row.val)}
                disabled={locked}
                onchange={(e) =>
                  scriptOptions.edit(row.key, e.currentTarget.checked)}
              />
            {:else if row.opt.kind === "int"}
              <input
                type="text"
                inputmode="numeric"
                id={row.id}
                data-option={row.key}
                value={String(row.val ?? "")}
                aria-invalid={parseWholeInt(row.val) == null
                  ? "true"
                  : undefined}
                disabled={locked}
                oninput={(e) =>
                  scriptOptions.edit(row.key, e.currentTarget.value)}
                onchange={(e) =>
                  scriptOptions.edit(row.key, e.currentTarget.value)}
              />
            {:else if row.opt.kind === "choice"}
              <select
                id={row.id}
                data-option={row.key}
                value={String(row.val ?? "")}
                disabled={locked}
                onchange={(e) =>
                  scriptOptions.edit(row.key, e.currentTarget.value)}
              >
                {#each row.opt.choices ?? [] as choice (choice)}
                  <option value={choice}>{plainLabel(choice)}</option>
                {/each}
              </select>
            {:else}
              <input
                type="text"
                id={row.id}
                data-option={row.key}
                value={String(row.val ?? "")}
                autocomplete="off"
                disabled={locked}
                oninput={(e) =>
                  scriptOptions.edit(row.key, e.currentTarget.value)}
                onchange={(e) =>
                  scriptOptions.edit(row.key, e.currentTarget.value)}
              />
            {/if}
          </div>
        {/each}
      </fieldset>
    {/each}

    {#if !locked}
      <div class="foot">
        <span role="status" class={invalid ? "bad" : undefined}>{footNote}</span>
        {#if editCount > 0}
          <button
            type="button"
            class="btn"
            data-do="options-discard"
            onclick={() => scriptOptions.discard()}
          >
            Discard
          </button>
        {:else}
          <button
            type="button"
            class="btn"
            data-do="options-reset"
            onclick={() => void scriptOptions.toDefaults()}
          >
            Reset to defaults
          </button>
        {/if}
        <button
          type="submit"
          class="btn pri"
          disabled={editCount === 0 || invalid}
        >
          Save options
        </button>
      </div>
    {/if}
  </form>
{/if}
