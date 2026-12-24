<script module lang="ts">
  export interface BulkLoadoutSelection {
    readonly name: string;
    readonly label: string;
    readonly stop: boolean;
    readonly ids: readonly string[];
  }
</script>

<script lang="ts">
  import { tick } from "svelte";
  import Who from "./Who.svelte";
  import { plural } from "../lib/format";
  import { nameOf, scriptRuns } from "../lib/model";
  import { monitor } from "../lib/state.svelte";
  import type { BotEntry } from "../lib/types";
  import {
    aggregateBulkLoadouts,
    capSentence,
    formatNamesList,
    missingLoadoutItems,
    readBotLoadouts,
    type BulkLoadoutChoice,
    type BulkLoadoutRead,
  } from "../lib/vault";

  let dialogEl: HTMLDialogElement | undefined = $state();
  let selectEl: HTMLSelectElement | undefined = $state();

  let active = $state<{
    readonly bots: readonly BotEntry[];
    readonly resolve: (value: BulkLoadoutSelection | null) => void;
  } | null>(null);

  let loading = $state(false);
  let reads = $state<Map<string, BulkLoadoutRead>>(new Map());
  let choices = $state<BulkLoadoutChoice[]>([]);
  let selectedKey = $state("");
  let stopScripts = $state(false);

  let controller: AbortController | null = null;
  let openSeq = 0;

  $effect(() => {
    return () => {
      if (controller) {
        controller.abort();
        controller = null;
      }
      const req = active;
      active = null;
      req?.resolve(null);
    };
  });

  export function chooseLoadout(
    bots: readonly BotEntry[],
  ): Promise<BulkLoadoutSelection | null> {
    if (active || document.querySelector("dialog[open]") || !dialogEl) {
      return Promise.resolve(null);
    }
    const seq = ++openSeq;
    loading = true;
    reads = new Map();
    choices = [];
    selectedKey = "";
    stopScripts = false;

    const ac = new AbortController();
    controller = ac;

    return new Promise<BulkLoadoutSelection | null>((resolve) => {
      active = { bots, resolve };
      dialogEl!.returnValue = "";
      dialogEl!.showModal();

      void Promise.all(
        bots.map(async (b) => {
          try {
            const result = await readBotLoadouts(b.id, ac.signal);
            return [b.id, { list: result.list }] as const;
          } catch (err) {
            return [
              b.id,
              {
                list: [],
                failed: err instanceof Error ? err.message : String(err),
              },
            ] as const;
          }
        }),
      ).then((entries) => {
        if (controller === ac) controller = null;
        if (ac.signal.aborted || seq !== openSeq || !active) return;
        const map = new Map<string, BulkLoadoutRead>(entries);
        reads = map;
        const list = aggregateBulkLoadouts(bots, map);
        choices = list;
        selectedKey = list[0]?.key ?? "";
        loading = false;
        if (list.length > 0) {
          void tick().then(() => selectEl?.focus());
        }
      });
    });
  }

  function handleClose() {
    if (controller) {
      controller.abort();
      controller = null;
    }
    const req = active;
    active = null;
    if (!req || !dialogEl) return;
    if (dialogEl.returnValue !== "ok" || loading) {
      req.resolve(null);
      return;
    }
    const chosen = choices.find((c) => c.key === selectedKey);
    if (!chosen) {
      req.resolve(null);
      return;
    }
    req.resolve({
      name: chosen.name,
      label: chosen.label,
      stop: stopScripts,
      ids: [...chosen.of.keys()],
    });
  }

  function handleCancel() {
    dialogEl?.close("cancel");
  }

  let failedReads = $derived.by(() => {
    if (!active) return [];
    return active.bots
      .map((b) => ({ bot: b, why: reads.get(b.id)?.failed ?? "" }))
      .filter((entry) => entry.why.length > 0);
  });

  let lackLines = $derived.by(() => {
    if (!active || loading || choices.length === 0) return [];
    const chosen = choices.find((c) => c.key === selectedKey);
    if (!chosen) return [];
    const lines: { readonly bot: BotEntry; readonly why: string }[] = [];
    for (const b of active.bots) {
      const set = chosen.of.get(b.id);
      const failed = reads.get(b.id)?.failed;
      const missing = set ? missingLoadoutItems(set) : [];
      const liveBot = monitor.byId(b.id) ?? b;
      const why = failed
        ? `couldn't be loaded: ${failed}`
        : !set
          ? "doesn't have this loadout (will be skipped)"
          : [
              missing.length > 0 && `missing ${formatNamesList(missing, 3)}`,
              scriptRuns(liveBot) &&
                !stopScripts &&
                "running a script (will be skipped)",
            ]
              .filter(Boolean)
              .join("; ");
      if (why) lines.push({ bot: b, why });
    }
    return lines;
  });
</script>

<dialog
  bind:this={dialogEl}
  id="loadoutDialog"
  aria-labelledby="loadoutTitle"
  aria-describedby="loadoutText"
  onclose={handleClose}
>
  <form method="dialog">
    <h2 id="loadoutTitle">
      {#if active}
        Equip loadout: {plural(active.bots.length, "bot")}
      {/if}
    </h2>
    <p id="loadoutText">
      {#if active}
        {#each active.bots as b, idx (b.id)}
          {#if idx > 0}{", "}{/if}<Who name={nameOf(b)} />
        {/each}
      {/if}
    </p>
    <div class="fields" id="loadoutFields">
      {#if loading}
        <p class="quiet" role="status">Loading loadouts…</p>
      {:else if choices.length === 0}
        <p class="quiet" role="status">
          {#if failedReads.length > 0}
            {#each failedReads as entry, idx (entry.bot.id)}
              {#if idx > 0}{" "}{/if}<Who name={nameOf(entry.bot)} />: {capSentence(
                entry.why,
              )}
            {/each}
          {:else}
            No loadouts saved yet. Use Save current in a bot's Vault to create
            one.
          {/if}
        </p>
      {:else if active}
        <label class="wide">
          Loadout
          <select bind:this={selectEl} name="set" bind:value={selectedKey}>
            {#each choices as choice (choice.key)}
              <option value={choice.key}>
                {choice.label}{choice.of.size < active.bots.length
                  ? ` (${choice.of.size} of ${active.bots.length} have it)`
                  : ""}
              </option>
            {/each}
          </select>
        </label>
        <label class="tick">
          <input type="checkbox" name="stop" bind:checked={stopScripts} />
          <span>Stop running scripts first</span>
        </label>
        <ul class="lacks" id="fillLacks" role="status">
          {#if lackLines.length > 0}
            {#each lackLines as line (line.bot.id)}
              <li><Who name={nameOf(line.bot)} /> {line.why}</li>
            {/each}
          {:else}
            <li>All selected bots have every item in this loadout.</li>
          {/if}
        </ul>
      {/if}
    </div>
    <div class="ends">
      <button class="btn" type="button" onclick={handleCancel}>Cancel</button>
      <button
        class="btn pri"
        value="ok"
        disabled={loading || choices.length === 0}
      >
        Equip
      </button>
    </div>
  </form>
</dialog>
