<script lang="ts">
  import Bar from "../../components/Bar.svelte";
  import MapName from "../../components/MapName.svelte";
  import Sparkline from "../../components/Sparkline.svelte";
  import {
    computeHourChart,
    computeSixHourChart,
    MEASURES,
  } from "../../lib/charts";
  import { exact, fmt, short } from "../../lib/format";
  import { processLine } from "../../lib/machines";
  import {
    EVENT_KIND,
    inGame,
    perHour,
    scriptRuns,
    stalledFor,
  } from "../../lib/model";
  import { monitor } from "../../lib/state.svelte";
  import type { BotDetail, BotEntry } from "../../lib/types";

  let {
    bot,
    detail,
  }: {
    bot: BotEntry;
    detail: BotDetail | null;
  } = $props();

  let snap = $derived(bot.snapshot);
  let live = $derived(inGame(bot));
  let now = $derived(monitor.state?.now ?? Date.now());
  let muted = $derived(monitor.isNoGainsMuted(bot));
  let quietMs = $derived(stalledFor(bot, monitor.state));
  let sixHours = $derived(monitor.botLook.hours === "6");

  let hourChartData = $derived(computeHourChart(bot, now));
  let sixHourChartData = $derived(
    detail
      ? computeSixHourChart(detail.history, monitor.botLook.measure, now)
      : null,
  );

  let sessionXpPerHour = $derived(
    snap?.session ? perHour(snap.session.xp, snap.session.seconds) : null,
  );

  const STAT_LABELS: readonly (readonly [
    keyof NonNullable<BotEntry["snapshot"]>["stats"],
    string,
  ])[] = [
    ["kills", "kill"],
    ["drops", "drop"],
    ["questsCompleted", "quest"],
    ["deaths", "death"],
    ["relogins", "relogin"],
  ];

  let statSums = $derived(
    snap?.stats
      ? STAT_LABELS.map(([key, singular]) => {
          const value = snap.stats[key] ?? 0;
          return {
            key,
            value,
            unit: value === 1 ? singular : `${singular}s`,
          };
        })
      : [],
  );
</script>

{#if muted && scriptRuns(bot)}
  <p class="aside">
    No-gains alerts are muted for this bot.
    {" "}
    <button
      type="button"
      class="link"
      data-mute="off"
      onclick={() => monitor.setNoGainsMuted(bot, false)}
    >
      Unmute
    </button>
  </p>
{:else if !muted && quietMs != null && scriptRuns(bot) && bot.stalledSince != null}
  <p class="aside warn">
    <span>
      No kills, gold, XP, drops, or quests since {short(bot.stalledSince)}. Some
      scripts wait intentionally.
    </span>
    {" "}
    <button
      type="button"
      class="link"
      data-mute="on"
      onclick={() => monitor.setNoGainsMuted(bot, true)}
    >
      Mute for this bot
    </button>
  </p>
{/if}

{#if live && snap}
  <div class="meters">
    <div class="meter">
      <p><span>HP</span><span><b>{fmt(snap.hp.cur)}</b> / {fmt(snap.hp.max)}</span></p>
      <Bar share={snap.hp.max ? snap.hp.cur / snap.hp.max : 0} kind="ok" />
    </div>
    <div class="meter">
      <p><span>MP</span><span><b>{fmt(snap.mp.cur)}</b> / {fmt(snap.mp.max)}</span></p>
      <Bar share={snap.mp.max ? snap.mp.cur / snap.mp.max : 0} kind="act" />
    </div>
    {#if snap.target}
      <div class="meter">
        <p>
          <span>{snap.target.name}</span>
          <span><b>{fmt(snap.target.hp)}</b> / {fmt(snap.target.maxHp)}</span>
        </p>
        <Bar
          share={snap.target.maxHp ? snap.target.hp / snap.target.maxHp : 0}
          kind="bad"
        />
      </div>
    {/if}
  </div>
{/if}

<section>
  <div class="title">
    <h3>{sixHours ? "Last 6 hours" : "Last hour"}</h3>
    <div class="seg" role="group">
      <button
        type="button"
        data-hours="1"
        aria-pressed={!sixHours}
        onclick={() => (monitor.botLook.hours = "1")}
      >
        1 hour
      </button>
      <button
        type="button"
        data-hours="6"
        aria-pressed={sixHours}
        onclick={() => (monitor.botLook.hours = "6")}
      >
        6 hours
      </button>
    </div>
  </div>
  {#if !sixHours}
    <Sparkline large={hourChartData} />
  {:else if sixHourChartData}
    <div class="seg" role="group">
      {#each MEASURES as [id, label] (id)}
        <button
          type="button"
          data-measure={id}
          aria-pressed={monitor.botLook.measure === id}
          onclick={() => (monitor.botLook.measure = id)}
        >
          {label}
        </button>
      {/each}
    </div>
    <Sparkline large={sixHourChartData} />
  {:else}
    <div class="waiting" role="status" aria-label="Loading 6-hour history">
      <i></i>
    </div>
  {/if}
</section>

{#if snap?.session || snap?.stats}
  <section>
    <h3>{bot.online ? "This run" : "Last run"}</h3>
    <p class="sums">
      {#if snap.session && bot.online}
        <span><b class="priv">+{fmt(snap.session.gold)}</b> gold</span>
        <span>
          <b>+{fmt(snap.session.xp)}</b> XP{sessionXpPerHour != null
            ? ` (${fmt(sessionXpPerHour)}/h)`
            : ""}
        </span>
      {/if}
      {#each statSums as stat (stat.key)}
        <span><b>{fmt(stat.value)}</b> {stat.unit}</span>
      {/each}
    </p>
  </section>
{/if}

<div class="two">
  <section>
    <h3>Latest events</h3>
    {#if bot.recent && bot.recent.length > 0}
      <ol class="events">
        {#each bot.recent.slice(0, 6) as ev (`${ev.seq} ${ev.at}`)}
          <li data-key={`${ev.seq} ${ev.at}`}>
            <time>{exact(ev.at)}</time>
            <i class={`dot ${EVENT_KIND[ev.kind] ?? "off"}`}></i>
            <span>{ev.kind === "drop" ? `Dropped ${ev.text ?? ""}` : (ev.text ?? "")}</span>
          </li>
        {/each}
      </ol>
    {:else}
      <p class="quiet">
        Drops, deaths, relogins, and script errors will appear here.
      </p>
    {/if}
  </section>

  <section>
    <h3>{bot.online ? "Location & info" : "Last known info"}</h3>
    {#if snap}
      <dl>
        {#if snap.map}
          <div><dt>Map</dt><dd><MapName map={snap.map} /></dd></div>
        {/if}
        {#if snap.cell}
          <div><dt>Cell</dt><dd>{snap.cell}, {snap.pad}</dd></div>
        {/if}
        {#if snap.server}
          <div><dt>Server</dt><dd>{snap.server}</dd></div>
        {/if}
        {#if snap.level}
          <div><dt>Level</dt><dd>{fmt(snap.level)}</dd></div>
        {/if}
        {#if snap.gold}
          <div><dt>Gold</dt><dd><span class="priv">{fmt(snap.gold)}</span></dd></div>
        {/if}
        {#if snap.coins}
          <div><dt>AdventureCoins</dt><dd>{fmt(snap.coins)}</dd></div>
        {/if}
        {#if snap.inventory.slots}
          <div>
            <dt>Bag</dt>
            <dd>{fmt(snap.inventory.used)} / {fmt(snap.inventory.slots)}</dd>
          </div>
        {/if}
        {#if bot.process}
          <div><dt>Process</dt><dd>{processLine(bot.process)}</dd></div>
        {/if}
      </dl>
    {:else}
      <p class="quiet">Not in game yet.</p>
    {/if}
  </section>

  {#if snap?.equipment && snap.equipment.length > 0}
    <section>
      <h3>Equipped</h3>
      <ul class="plain">
        {#each snap.equipment as item, idx (`${item}-${idx}`)}
          <li>{item}</li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if snap?.quests && snap.quests.length > 0}
    <section>
      <h3>Active quests</h3>
      <ul class="plain">
        {#each snap.quests as quest, idx (`${quest}-${idx}`)}
          <li>{quest}</li>
        {/each}
      </ul>
    </section>
  {/if}
</div>
