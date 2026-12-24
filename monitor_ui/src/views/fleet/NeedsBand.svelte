<script lang="ts">
  import CommandButton from "../../components/CommandButton.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import Who from "../../components/Who.svelte";
  import { fmt } from "../../lib/format";
  import { goldPerHour, nameOf, scriptRuns } from "../../lib/model";
  import { router } from "../../lib/router.svelte";
  import { monitor } from "../../lib/state.svelte";

  let liveBots = $derived(monitor.bots.filter((b) => b.online));
  let runningCount = $derived(liveBots.filter(scriptRuns).length);
  let totalKills = $derived(
    liveBots.reduce((sum, b) => sum + (b.snapshot?.stats.kills ?? 0), 0),
  );
  let totalGold = $derived(
    liveBots.reduce((sum, b) => sum + (goldPerHour(b) ?? 0), 0),
  );

  type NeedsRow =
    | {
        readonly key: string;
        readonly kind: "bad" | "warn";
        readonly type: "bot";
        readonly botId: string;
        readonly name: string;
        readonly why: string;
        readonly openSection: "overview" | "log";
        readonly bot: (typeof monitor.botNeeds)[number]["bot"];
        readonly command: (typeof monitor.botNeeds)[number]["command"];
      }
    | {
        readonly key: string;
        readonly kind: "bad" | "warn";
        readonly type: "machine";
        readonly name: string;
        readonly secret: boolean;
        readonly why: string;
      };

  let rows = $derived<NeedsRow[]>(
    [
      ...monitor.botNeeds.map(
        (entry): NeedsRow => ({
          key: entry.bot.id,
          kind: entry.kind,
          type: "bot",
          botId: entry.bot.id,
          name: nameOf(entry.bot),
          why: entry.why,
          openSection: entry.open === "log" ? "log" : "overview",
          bot: entry.bot,
          command: entry.command,
        }),
      ),
      ...monitor.machineTroubles.map(
        (m): NeedsRow => ({
          key: `machine ${m.host} ${m.about} ${m.id ?? ""}`,
          kind: m.kind,
          type: "machine",
          name: m.who,
          secret: m.secret === true,
          why: m.why,
        }),
      ),
    ].sort((a, b) => (a.kind === "bad" ? 0 : 1) - (b.kind === "bad" ? 0 : 1)),
  );
</script>

{#if monitor.bots.length > 0}
  {#if rows.length === 0}
    <section class="needs calm">
      <h2>
        {#if liveBots.length > 0}
          <StateBadge
            kind="ok"
            text={liveBots.length === 1
              ? "Your bot is running smoothly."
              : `All ${liveBots.length} bots are running smoothly.`}
          />
        {:else}
          No bots are online.
        {/if}
      </h2>
      {#if liveBots.length > 0}
        <p class="sum">
          {runningCount} of {liveBots.length} running · <span class="priv">{fmt(totalGold)}</span> gold/h · {fmt(totalKills)} kills
        </p>
      {/if}
    </section>
  {:else}
    <section class="needs" aria-labelledby="needsTitle">
      <h2 id="needsTitle">Needs you <em>{rows.length}</em></h2>
      {#if liveBots.length > 0}
        <p class="sum">
          {runningCount} of {liveBots.length} running · <span class="priv">{fmt(totalGold)}</span> gold/h · {fmt(totalKills)} kills
        </p>
      {/if}
      <ul>
        {#each rows as row (row.key)}
          <li data-key={row.key}>
            <i class={`dot ${row.kind}`}></i>
            {#if row.type === "bot" || row.secret}
              <Who name={row.name} />
            {:else}
              <b>{row.name}</b>
            {/if}
            <span>{row.why}</span>
            <span class="acts">
              {#if row.type === "bot"}
                {#if row.command && !monitor.readOnlyOf(row.bot)}
                  <CommandButton bot={row.bot} command={row.command} />
                {:else}
                  <button
                    type="button"
                    class="btn"
                    data-open={row.botId}
                    data-section={row.openSection}
                    onclick={() => void router.openBot(row.botId, row.openSection)}
                  >
                    {row.openSection === "log" ? "Open log" : "Details"}
                  </button>
                {/if}
              {:else}
                <button
                  type="button"
                  class="btn"
                  data-go="machines"
                  onclick={() => void router.go({ page: "machines" })}
                >
                  Details
                </button>
              {/if}
            </span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}
{/if}
