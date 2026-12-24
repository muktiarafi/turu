<script lang="ts">
  import CommandButton from "../../components/CommandButton.svelte";
  import Icon from "../../components/Icon.svelte";
  import { clock } from "../../lib/format";
  import {
    appliesTo,
    can,
    LOAD,
    paused,
    scriptRuns,
    START,
  } from "../../lib/model";
  import { picker } from "../../lib/picker.svelte";
  import { monitor } from "../../lib/state.svelte";
  import type { BotEntry } from "../../lib/types";
  import SchedulerPanel from "./SchedulerPanel.svelte";
  import ScriptOptionsForm from "./ScriptOptionsForm.svelte";

  let { bot }: { bot: BotEntry } = $props();

  let snap = $derived(bot.snapshot);
  let scriptName = $derived(snap?.script.name ?? null);
  let hasScheduler = $derived(
    !bot.online || can(bot, "scheduler", monitor.hostCapabilities),
  );
  let activeTab = $derived<"script" | "playlist">(
    hasScheduler && monitor.botLook.scriptsTab === "playlist"
      ? "playlist"
      : "script",
  );
  let whyReadOnly = $derived(monitor.readOnlyOf(bot));
  let mayLoad = $derived(
    !whyReadOnly && appliesTo(LOAD.route, bot, monitor.hostCapabilities),
  );
  let mayStart = $derived(
    !whyReadOnly && appliesTo(START.route, bot, monitor.hostCapabilities),
  );

  let statusText = $derived.by(() => {
    if (!scriptName) {
      return mayLoad
        ? "Choose a script to load or start."
        : "Load a script in Turu to see it here.";
    }
    if (scriptRuns(bot) && snap) {
      return `${paused(bot) ? "Paused" : "Running"} for ${clock(snap.stats.runSeconds)}.`;
    }
    if (bot.online && snap) {
      return snap.script.status === "[Error]"
        ? "Stopped with an error. Check the Log tab for details."
        : "Not running.";
    }
    return "Loaded when last seen.";
  });
</script>

{#snippet scriptTabBody()}
  <section>
    <h3>{scriptName ?? "No script"}</h3>
    <p class="quiet">{statusText}</p>
    {#if mayStart || mayLoad}
      <div class="acts">
        {#if mayStart}
          <CommandButton {bot} command={START} filled={false} />
        {/if}
        {#if mayLoad}
          <button
            type="button"
            class={`btn${!scriptName ? " pri" : ""}`}
            data-key="picker"
            data-do="picker"
            onclick={() => void picker.openForBots([bot.id], false)}
          >
            <Icon name="scripts" />
            <span>{scriptName ? "Change script" : "Choose a script"}</span>
          </button>
        {/if}
      </div>
    {/if}
    {#if whyReadOnly && bot.online}
      <p class="aside">{whyReadOnly}</p>
    {/if}
  </section>

  <section>
    <h3>Script Options</h3>
    <ScriptOptionsForm {bot} />
  </section>
{/snippet}

{#if hasScheduler}
  <div class="tabs" role="tablist" aria-label="Scripts">
    <button
      type="button"
      role="tab"
      id="scripts-tab-script"
      data-scripts-tab="script"
      aria-selected={activeTab === "script"}
      tabindex={activeTab === "script" ? 0 : -1}
      onclick={() => (monitor.botLook.scriptsTab = "script")}
    >
      <b>Script &amp; Options</b>
    </button>
    <button
      type="button"
      role="tab"
      id="scripts-tab-playlist"
      data-scripts-tab="playlist"
      aria-selected={activeTab === "playlist"}
      tabindex={activeTab === "playlist" ? 0 : -1}
      onclick={() => (monitor.botLook.scriptsTab = "playlist")}
    >
      <b>Playlist</b>
      {#if snap?.script.scheduler}
        <span class="ok">Running</span>
      {/if}
    </button>
  </div>

  {#if activeTab === "playlist"}
    <div role="tabpanel" aria-labelledby="scripts-tab-playlist">
      <SchedulerPanel {bot} />
    </div>
  {:else}
    <div role="tabpanel" aria-labelledby="scripts-tab-script">
      {@render scriptTabBody()}
    </div>
  {/if}
{:else}
  {@render scriptTabBody()}
{/if}
