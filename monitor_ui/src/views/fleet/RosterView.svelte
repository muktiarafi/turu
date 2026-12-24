<script lang="ts">
  import Bar from "../../components/Bar.svelte";
  import Icon from "../../components/Icon.svelte";
  import MapName from "../../components/MapName.svelte";
  import Sparkline from "../../components/Sparkline.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import { computeTrace } from "../../lib/charts";
  import { clock, fmt, plural, span } from "../../lib/format";
  import { machineLine, machineNamed } from "../../lib/machines";
  import {
    goldPerHour,
    inGame,
    machineOf,
    nameOf,
    paused,
    placeInfo,
    scriptRuns,
  } from "../../lib/model";
  import { router } from "../../lib/router.svelte";
  import { monitor } from "../../lib/state.svelte";
  import type { BotEntry } from "../../lib/types";

  let {
    openId = null,
    onClearFilter,
  }: {
    openId: string | null;
    onClearFilter: () => void;
  } = $props();

  const NONE = -Infinity;

  type SortExtractor = (b: BotEntry) => string | number;

  const STATUS_COLUMNS: readonly {
    readonly title: string;
    readonly cls: string;
    readonly sortBy?: SortExtractor;
  }[] = [
    { title: "Status", cls: "c-state", sortBy: (b) => monitor.statusOf(b)[0] },
    { title: "Character", cls: "c-who", sortBy: nameOf },
    {
      title: "Script",
      cls: "c-script",
      sortBy: (b) => b.snapshot?.script.name ?? "",
    },
    { title: "Map", cls: "c-map", sortBy: (b) => b.snapshot?.map ?? "" },
    { title: "HP, MP", cls: "c-vitals" },
    {
      title: "Last hour",
      cls: "c-trace",
      sortBy: (b) => (b.hour ?? []).reduce<number>((sum, v) => sum + (v ?? 0), 0),
    },
    { title: "Gold/h", cls: "c-gold", sortBy: (b) => goldPerHour(b) ?? NONE },
  ];

  const ACCOUNTS_COLUMNS: readonly {
    readonly title: string;
    readonly num?: boolean;
    readonly sortBy: SortExtractor;
  }[] = [
    { title: "Character", sortBy: nameOf },
    { title: "Level", num: true, sortBy: (b) => b.snapshot?.level ?? NONE },
    { title: "Class", sortBy: (b) => b.snapshot?.class ?? "" },
    { title: "Gold", num: true, sortBy: (b) => b.snapshot?.gold ?? NONE },
    { title: "AC", num: true, sortBy: (b) => b.snapshot?.coins ?? NONE },
    {
      title: "Bag",
      num: true,
      sortBy: (b) => b.snapshot?.inventory.used ?? NONE,
    },
    { title: "Map", sortBy: (b) => b.snapshot?.map ?? "" },
  ];

  const TOTALS_COLUMNS: readonly {
    readonly title: string;
    readonly key?: keyof NonNullable<BotEntry["snapshot"]>["stats"];
    readonly num?: boolean;
    readonly sortBy: SortExtractor;
  }[] = [
    { title: "Character", sortBy: nameOf },
    {
      title: "Kills",
      key: "kills",
      num: true,
      sortBy: (b) => b.snapshot?.stats.kills ?? NONE,
    },
    {
      title: "Drops",
      key: "drops",
      num: true,
      sortBy: (b) => b.snapshot?.stats.drops ?? NONE,
    },
    {
      title: "Quests",
      key: "questsCompleted",
      num: true,
      sortBy: (b) => b.snapshot?.stats.questsCompleted ?? NONE,
    },
    {
      title: "Deaths",
      key: "deaths",
      num: true,
      sortBy: (b) => b.snapshot?.stats.deaths ?? NONE,
    },
    {
      title: "Relogins",
      key: "relogins",
      num: true,
      sortBy: (b) => b.snapshot?.stats.relogins ?? NONE,
    },
  ];

  let visibleBots = $derived(monitor.shownBots);

  function sortList(list: readonly BotEntry[]): BotEntry[] {
    const s = monitor.sort;
    if (!s) return [...list];
    const extractor =
      monitor.view === "status"
        ? STATUS_COLUMNS[s.column]?.sortBy
        : monitor.view === "accounts"
          ? ACCOUNTS_COLUMNS[s.column]?.sortBy
          : TOTALS_COLUMNS[s.column]?.sortBy;
    if (!extractor) return [...list];
    const dir = s.down ? -1 : 1;
    return [...list].sort((a, b) => {
      const x = extractor(a);
      const y = extractor(b);
      if (typeof x === "string" && typeof y === "string") {
        return x.localeCompare(y) * dir;
      }
      return (x < y ? -1 : x > y ? 1 : 0) * dir;
    });
  }

  let tableRows = $derived(sortList(visibleBots));

  let statusGroups = $derived.by(() => {
    const now = monitor.state?.now ?? Date.now();
    const onlineNames = [
      ...new Set(visibleBots.filter((b) => b.online).map(machineOf)),
    ];
    const buildGroup = (name: string, key: string, bots: BotEntry[]) => {
      const machine =
        key === "off" ? undefined : machineNamed(monitor.machines, name);
      return {
        name,
        key,
        subtitle: [plural(bots.length, "bot"), machine ? machineLine(machine) : ""]
          .filter(Boolean)
          .join(" · "),
        allPicked: bots.every((b) => monitor.picked.has(b.id)),
        bots,
        rows: bots.map((b) => {
          const [stateLabel, stateKind] = monitor.statusOf(b);
          const [scriptName, scriptUnder] = scriptLine(b);
          return {
            bot: b,
            stateLabel,
            stateKind,
            scriptName,
            scriptUnder,
            gold: goldPerHour(b),
            live: inGame(b),
            place: placeInfo(b),
            traceData: computeTrace(b, now),
          };
        }),
      };
    };
    const groups = onlineNames.map((name) =>
      buildGroup(
        name,
        `on ${name}`,
        sortList(visibleBots.filter((b) => b.online && machineOf(b) === name)),
      ),
    );
    const offline = visibleBots.filter((b) => !b.online);
    if (offline.length > 0) {
      groups.push(buildGroup("Offline", "off", sortList(offline)));
    }
    return groups;
  });

  function ariaSort(col: number): "ascending" | "descending" | undefined {
    if (monitor.sort?.column !== col) return undefined;
    return monitor.sort.down ? "descending" : "ascending";
  }

  function seenAgo(b: BotEntry): string {
    if (!b.lastSeen || !monitor.state) return "seen earlier";
    return `seen ${span(monitor.state.now - b.lastSeen)} ago`;
  }

  function scriptLine(b: BotEntry): readonly [string, string] {
    const s = b.snapshot;
    if (!s?.script.name) {
      return ["No script", s?.auto && b.online ? s.auto : ""];
    }
    if (!b.online) return [s.script.name, seenAgo(b)];
    return [
      s.script.name,
      scriptRuns(b) && s.stats.runSeconds != null
        ? `${clock(s.stats.runSeconds)}${paused(b) ? ", paused" : ""}`
        : s.script.status.replace(/^\[|\]$/g, "").toLowerCase(),
    ];
  }

  function toggleGroupPick(groupBots: readonly BotEntry[]) {
    const allPicked = groupBots.every((b) => monitor.picked.has(b.id));
    for (const b of groupBots) {
      monitor.setPicked(b.id, !allPicked);
    }
  }

  function handleRowClick(event: MouseEvent, botId: string) {
    const target = event.target as HTMLElement | null;
    if (target?.closest("input, label.c-pick, button")) return;
    if (window.getSelection()?.toString()) return;
    if (monitor.selecting) {
      monitor.setPicked(botId, !monitor.picked.has(botId));
    } else {
      void router.openBot(botId);
    }
  }

  function handleOpenClick(botId: string) {
    if (monitor.selecting) {
      monitor.setPicked(botId, !monitor.picked.has(botId));
    } else {
      void router.openBot(botId);
    }
  }
</script>

{#if !monitor.state}
  <div class="sheet waiting" role="status" aria-label="Loading the bots">
    {#each [0, 1, 2, 3] as idx (idx)}
      <div class="row"><i></i><i></i><i></i><i></i></div>
    {/each}
  </div>
{:else if visibleBots.length === 0}
  {#if monitor.bots.length > 0}
    <div class="sheet empty">
      <h2>No bots match “{monitor.filter.trim()}”</h2>
      <p>
        Search matches character names, status, scripts, maps, and machines.
      </p>
      <button
        type="button"
        class="btn"
        data-do="clear-filter"
        onclick={onClearFilter}
      >
        Clear filter
      </button>
    </div>
  {:else}
    <div class="sheet empty">
      <h2>No bots connected yet</h2>
      <p>
        Open a game tab in Turu or start an Army to see your bots here.
      </p>
      <p>
        To monitor bots on another computer, set up Report to Another Monitor
        under Options › Application.
      </p>
    </div>
  {/if}
{:else if monitor.view !== "status"}
  <div class="sheet scroll" data-key={monitor.view}>
    <table>
      <thead>
        <tr>
          <td class="c-pick"></td>
          {#if monitor.view === "accounts"}
            {#each ACCOUNTS_COLUMNS as col, i (col.title)}
              <th scope="col" class={col.num ? "num" : undefined} aria-sort={ariaSort(i)}>
                <button
                  type="button"
                  data-sort={i}
                  onclick={() => monitor.toggleSort(i)}
                >
                  {col.title}
                  {#if monitor.sort?.column === i}
                    <Icon name={monitor.sort.down ? "down" : "sort"} />
                  {/if}
                </button>
              </th>
            {/each}
          {:else}
            {#each TOTALS_COLUMNS as col, i (col.title)}
              <th scope="col" class={col.num ? "num" : undefined} aria-sort={ariaSort(i)}>
                <button
                  type="button"
                  data-sort={i}
                  onclick={() => monitor.toggleSort(i)}
                >
                  {col.title}
                  {#if monitor.sort?.column === i}
                    <Icon name={monitor.sort.down ? "down" : "sort"} />
                  {/if}
                </button>
              </th>
            {/each}
          {/if}
        </tr>
      </thead>
      <tbody>
        {#each tableRows as b (b.id)}
          <tr data-key={b.id} aria-current={openId === b.id ? "true" : undefined}>
            <td class="c-pick">
              <input
                type="checkbox"
                data-pick={b.id}
                aria-label={`Select ${nameOf(b)}`}
                checked={monitor.picked.has(b.id)}
                onchange={(e) => monitor.setPicked(b.id, e.currentTarget.checked)}
              />
            </td>
            {#if monitor.view === "accounts"}
              <td>
                <button
                  type="button"
                  class="name priv"
                  data-open={b.id}
                  onclick={() => handleOpenClick(b.id)}
                >
                  {nameOf(b)}
                </button>
              </td>
              <td class="num">{fmt(b.snapshot?.level)}</td>
              <td>{b.snapshot?.class ?? "–"}</td>
              <td class="num"><span class="priv">{fmt(b.snapshot?.gold)}</span></td>
              <td class="num">{fmt(b.snapshot?.coins)}</td>
              <td class="num">
                {b.snapshot?.inventory.slots
                  ? `${fmt(b.snapshot.inventory.used)} / ${fmt(b.snapshot.inventory.slots)}`
                  : "–"}
              </td>
              <td>
                {#if inGame(b)}
                  <MapName map={b.snapshot?.map} />
                {:else}
                  –
                {/if}
              </td>
            {:else}
              <td>
                <button
                  type="button"
                  class="name priv"
                  data-open={b.id}
                  onclick={() => handleOpenClick(b.id)}
                >
                  {nameOf(b)}
                </button>
              </td>
              <td class="num">{fmt(b.snapshot?.stats.kills)}</td>
              <td class="num">{fmt(b.snapshot?.stats.drops)}</td>
              <td class="num">{fmt(b.snapshot?.stats.questsCompleted)}</td>
              <td class="num">{fmt(b.snapshot?.stats.deaths)}</td>
              <td class="num">{fmt(b.snapshot?.stats.relogins)}</td>
            {/if}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{:else}
  <div class="sheet" data-key="status">
    {#each statusGroups as group (group.key)}
      <section class="group" data-key={group.key} aria-label={group.name}>
        <h2>
          <span>{group.name}</span>
          <small>{group.subtitle}</small>
          {#if monitor.picked.size > 0 || monitor.selecting}
            <button
              type="button"
              class="link"
              data-pick-group={group.key}
              onclick={() => toggleGroupPick(group.bots)}
            >
              {group.allPicked ? "Select none" : "Select all"}
            </button>
          {/if}
        </h2>
        <div class="row head">
          <span class="c-pick"></span>
          {#each STATUS_COLUMNS as col, i (col.title)}
            <span class={col.cls}>
              {#if col.sortBy}
                <button
                  type="button"
                  data-sort={i}
                  onclick={() => monitor.toggleSort(i)}
                >
                  {col.title}
                  {#if monitor.sort?.column === i}
                    <Icon name={monitor.sort.down ? "down" : "sort"} />
                  {/if}
                </button>
              {:else}
                {col.title}
              {/if}
            </span>
          {/each}
        </div>
        {#each group.rows as item (item.bot.id)}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div
            class={`row${item.bot.online ? "" : " off"}${monitor.picked.has(item.bot.id) ? " picked" : ""}`}
            data-key={item.bot.id}
            data-row={item.bot.id}
            aria-current={openId === item.bot.id ? "true" : undefined}
            onclick={(e) => handleRowClick(e, item.bot.id)}
          >
            <label class="c-pick">
              <input
                type="checkbox"
                data-pick={item.bot.id}
                aria-label={`Select ${nameOf(item.bot)}`}
                checked={monitor.picked.has(item.bot.id)}
                onchange={(e) =>
                  monitor.setPicked(item.bot.id, e.currentTarget.checked)}
              />
            </label>
            <div class="c-state">
              <StateBadge kind={item.stateKind} text={item.stateLabel} />
            </div>
            <div class="c-who">
              <button
                type="button"
                class="name priv"
                data-open={item.bot.id}
                onclick={() => handleOpenClick(item.bot.id)}
              >
                {nameOf(item.bot)}
              </button>
              <small>
                {item.place.prefix}{#if item.place.privLabel}<span class="priv">{item.place.privLabel}</span>{/if}
              </small>
            </div>
            <div class="c-script">
              <span title={item.scriptName}>{item.scriptName}</span>
              <small>{item.scriptUnder}</small>
            </div>
            <div class="c-map">
              {#if item.live && item.bot.snapshot}
                <span><MapName map={item.bot.snapshot.map} /></span>
                <small>{item.bot.snapshot.cell}, {item.bot.snapshot.pad}</small>
              {/if}
            </div>
            <div class="c-vitals">
              {#if item.live && item.bot.snapshot}
                <span title={`HP ${fmt(item.bot.snapshot.hp.cur)} / ${fmt(item.bot.snapshot.hp.max)}`}>
                  <Bar
                    share={item.bot.snapshot.hp.max
                      ? item.bot.snapshot.hp.cur / item.bot.snapshot.hp.max
                      : 0}
                    kind="ok"
                  />
                </span>
                <span title={`MP ${fmt(item.bot.snapshot.mp.cur)} / ${fmt(item.bot.snapshot.mp.max)}`}>
                  <Bar
                    share={item.bot.snapshot.mp.max
                      ? item.bot.snapshot.mp.cur / item.bot.snapshot.mp.max
                      : 0}
                    kind="act"
                  />
                </span>
              {/if}
            </div>
            <div class="c-trace">
              <Sparkline trace={item.traceData} />
            </div>
            <div class="c-gold">
              <b class="priv">{item.gold == null ? "–" : fmt(item.gold)}</b>
              <small>gold/h</small>
            </div>
          </div>
        {/each}
      </section>
    {/each}
  </div>
{/if}
