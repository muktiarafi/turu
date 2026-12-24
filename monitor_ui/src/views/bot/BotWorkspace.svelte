<script lang="ts">
  import { untrack } from "svelte";
  import CommandButton from "../../components/CommandButton.svelte";
  import Icon from "../../components/Icon.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import { botPath, getJson } from "../../lib/api";
  import { commands } from "../../lib/commands.svelte";
  import { brief, clock, fmt, span } from "../../lib/format";
  import {
    appliesTo,
    can,
    CLOSE,
    FOCUS,
    FORGET,
    goldPerHour,
    inGame,
    LOAD,
    machineOf,
    MANUAL_HOLD,
    MANUAL_RELEASE,
    nameOf,
    paused,
    placeInfo,
    RESTART,
    runCommands,
    scriptRuns,
    sectionsOf,
    type CommandDef,
  } from "../../lib/model";
  import { notify } from "../../lib/notify.svelte";
  import { router } from "../../lib/router.svelte";
  import { picker } from "../../lib/picker.svelte";
  import { monitor } from "../../lib/state.svelte";
  import type { BotDetail, BotEntry, BotSection } from "../../lib/types";
  import ChatSection from "./ChatSection.svelte";
  import ControlSection from "./ControlSection.svelte";
  import LogSection from "./LogSection.svelte";
  import OverviewSection from "./OverviewSection.svelte";
  import ScriptsSection from "./ScriptsSection.svelte";
  import VaultSection from "./VaultSection.svelte";

  let {
    bot,
    section,
    bodyEl = $bindable(),
  }: {
    bot: BotEntry | undefined;
    section: BotSection;
    bodyEl?: HTMLDivElement;
  } = $props();

  let botMenuBtnEl: HTMLButtonElement | undefined = $state();
  let botMenuEl: HTMLDivElement | undefined = $state();
  let switcherEl: HTMLDivElement | undefined = $state();

  // On-demand `GET /api/bots/<id>` detail (full events & 6-hour history).
  let detailCache = $state<{
    readonly id: string;
    readonly newest: number;
    readonly tick: number;
    readonly at: number;
    readonly data: BotDetail;
  } | null>(null);
  let detailRefreshTick = $state(0);
  let detailFetchDone = $state(0);

  let botId = $derived(bot?.id ?? null);
  let newestSeq = $derived(bot?.recent?.[0]?.seq ?? -1);
  let availableSections = $derived(sectionsOf(bot, monitor.hostCapabilities));
  let activeSection = $derived<BotSection>(
    availableSections.some(([id]) => id === section) ? section : "overview",
  );
  let needsDetail = $derived(
    botId != null &&
      (activeSection === "overview"
        ? monitor.botLook.hours === "6"
        : activeSection === "log" && monitor.botLook.log === "events"),
  );

  let detailForBot = $derived<BotDetail | null>(
    botId != null && detailCache?.id === botId ? detailCache.data : null,
  );

  let inFlight: { id: string; controller: AbortController } | null = null;

  // Manage 60 s refresh cadence and abort any in-flight fetch when switching bots, closing, or unmounting.
  $effect(() => {
    const id = botId;
    const needed = needsDetail;
    if (needed && id != null) {
      untrack(() => {
        if (
          detailCache?.id === id &&
          performance.now() - detailCache.at >= 60_000
        ) {
          detailRefreshTick += 1;
        }
      });
    }
    const timer =
      needed && id != null
        ? setInterval(() => {
            detailRefreshTick += 1;
          }, 60_000)
        : null;
    return () => {
      if (timer != null) clearInterval(timer);
      if (inFlight) {
        inFlight.controller.abort();
        inFlight = null;
      }
    };
  });

  $effect(() => {
    const id = botId;
    const needed = needsDetail;
    const newest = newestSeq;
    const tickNum = detailRefreshTick;
    void detailFetchDone;
    if (!needed || id == null) return;

    untrack(() => {
      if (inFlight?.id === id) return;
      if (
        detailCache &&
        detailCache.id === id &&
        detailCache.newest === newest &&
        detailCache.tick === tickNum
      ) {
        return;
      }

      const startedAt = performance.now();
      const controller = new AbortController();
      inFlight = { id, controller };
      getJson<BotDetail>(botPath(id), controller.signal)
        .then(
          (data) => {
            if (controller.signal.aborted) return;
            detailCache = { id, newest, tick: tickNum, at: startedAt, data };
          },
          () => {
            if (controller.signal.aborted) return;
            detailCache = {
              id,
              newest,
              tick: tickNum,
              at: startedAt,
              data:
                detailCache?.id === id
                  ? detailCache.data
                  : { events: [], history: [] },
            };
          },
        )
        .finally(() => {
          if (inFlight?.controller === controller) {
            inFlight = null;
            if (!controller.signal.aborted) {
              detailFetchDone += 1;
            }
          }
        });
    });
  });

  let switcherBots = $derived.by(() => {
    const troubled = new Set(monitor.botNeeds.map((n) => n.bot.id));
    return [...monitor.bots]
      .sort((a, b) => Number(troubled.has(b.id)) - Number(troubled.has(a.id)))
      .map((item) => {
        const [label, kind] = monitor.statusOf(item);
        return { item, label, kind };
      });
  });

  let botView = $derived.by(() => {
    const b = bot;
    if (!b) return null;
    const [stateLabel, stateKind] = monitor.statusOf(b);
    const place = placeInfo(b);
    const snap = b.snapshot;
    const gold = goldPerHour(b);
    const ro = monitor.readOnlyOf(b);
    const runBtns = ro ? [] : runCommands(b, monitor.hostCapabilities);
    const mayLoad = !ro && appliesTo(LOAD.route, b, monitor.hostCapabilities);
    const showHold =
      !ro && inGame(b) && can(b, "manualHold", monitor.hostCapabilities);
    const idleFacts = [
      snap?.auto,
      snap?.script.name
        ? snap.script.status.replace(/^\[|\]$/g, "").toLowerCase()
        : "",
    ]
      .filter(Boolean)
      .join(" · ");
    return {
      bot: b,
      stateLabel,
      stateKind,
      place,
      snap,
      gold,
      runBtns,
      mayLoad,
      showHold,
      idleFacts,
    };
  });

  let answer = $derived(bot ? commands.answerOf(bot.id) : null);
  let botMuted = $derived(bot ? notify.isQuiet(bot) : false);

  let canFocus = $derived(
    Boolean(
      bot &&
        !monitor.readOnlyOf(bot) &&
        bot.online &&
        !bot.machine &&
        bot.kind === "tab" &&
        monitor.hostCapabilities?.canFocusTabs,
    ),
  );
  let canRestart = $derived(
    Boolean(
      bot &&
        !monitor.readOnlyOf(bot) &&
        bot.online &&
        !bot.machine &&
        bot.kind === "army",
    ),
  );
  let canClose = $derived(
    Boolean(
      bot &&
        !monitor.readOnlyOf(bot) &&
        bot.online &&
        !bot.machine &&
        ((bot.kind === "tab" && monitor.hostCapabilities?.canCloseTabs) ||
          bot.kind === "army"),
    ),
  );
  let canForget = $derived(
    Boolean(
      bot &&
        !monitor.readOnlyOf(bot) &&
        appliesTo(FORGET.route, bot, monitor.hostCapabilities),
    ),
  );

  $effect(() => {
    if (!bot && botMenuEl?.matches(":popover-open")) {
      botMenuEl.hidePopover();
    }
  });

  function positionBotMenu(event: ToggleEvent) {
    if (event.newState !== "open" || !botMenuBtnEl || !botMenuEl) return;
    const at = botMenuBtnEl.getBoundingClientRect();
    botMenuEl.style.maxHeight = `${Math.max(120, window.innerHeight - at.bottom - 16)}px`;
    botMenuEl.style.top = `${at.bottom + 6}px`;
    botMenuEl.style.right = `${Math.max(8, window.innerWidth - at.right)}px`;
    botMenuEl.style.left = "auto";
  }

  function runMenuCommand(b: BotEntry, command: CommandDef, done: string) {
    if (botMenuEl?.matches(":popover-open")) botMenuEl.hidePopover();
    void commands.run(b, command, done);
  }

  function toggleQuietFromMenu(b: BotEntry) {
    if (botMenuEl?.matches(":popover-open")) botMenuEl.hidePopover();
    notify.toggleQuiet(b);
  }

  function pickBotFromSwitcher(id: string) {
    if (switcherEl?.matches(":popover-open")) switcherEl.hidePopover();
    void router.openBot(id);
  }
</script>

<section class="ws" id="bot" aria-labelledby="botName">
  <header class="hd" id="botHead">
    {#if !bot}
      <button
        type="button"
        class="btn sq back"
        data-do="close-bot"
        aria-label="Back to bots"
        onclick={() => void router.closeBot()}
      >
        <Icon name="back" />
      </button>
      <div class="who"><h2 id="botName">Bot not found</h2></div>
      <button
        type="button"
        class="btn sq close"
        data-do="close-bot"
        aria-label="Close"
        onclick={() => void router.closeBot()}
      >
        <Icon name="x" />
      </button>
    {:else if botView}
      <button
        type="button"
        class="btn sq back"
        data-do="close-bot"
        aria-label="Back to the bots"
        onclick={() => void router.closeBot()}
      >
        <Icon name="back" />
      </button>
      <div class="who">
        <h2 id="botName"><span class="priv">{nameOf(botView.bot)}</span></h2>
        <p>
          <StateBadge kind={botView.stateKind} text={botView.stateLabel} />
          <span>
            {botView.place.prefix}{#if botView.place.privLabel}<span class="priv">{botView.place.privLabel}</span>{/if} on {machineOf(botView.bot)}{#if botView.snap?.class}{" · "}{botView.snap.class}{botView.snap.level ? ` ${botView.snap.level}` : ""}{/if}
          </span>
        </p>
      </div>
      {#if notify.telling && botView.bot.snapshot?.name}
        <button
          type="button"
          class="btn sq"
          data-key="bell"
          data-do="quiet-bot"
          aria-pressed={botMuted}
          aria-label="Mute this bot's notifications"
          title={botMuted ? "Muted" : "Mute this bot's notifications"}
          onclick={() => notify.toggleQuiet(botView.bot)}
        >
          <Icon name={botMuted ? "belloff" : "bell"} />
        </button>
      {/if}
      <button
        bind:this={botMenuBtnEl}
        type="button"
        class="btn sq"
        id="botMenuBtn"
        popovertarget="botMenu"
        aria-label="More actions"
      >
        <Icon name="more" />
      </button>
      <button
        type="button"
        class="btn sq switch-bot"
        popovertarget="switcher"
        aria-label="Another bot"
      >
        <Icon name="down" />
      </button>
      <button
        type="button"
        class="btn sq close"
        data-do="close-bot"
        aria-label="Close"
        onclick={() => void router.closeBot()}
      >
        <Icon name="x" />
      </button>
    {/if}
  </header>

  <div class="run" id="botRun">
    {#if botView}
      <div class="what">
        <b title={botView.snap?.script.name ?? ""}>
          {botView.snap?.script.name ?? "No script"}
        </b>
        <small>
          {#if !botView.bot.online}
            Last seen {botView.bot.lastSeen && monitor.state
              ? `${span(monitor.state.now - botView.bot.lastSeen)} ago`
              : "earlier"}
          {:else if scriptRuns(botView.bot) && botView.snap}
            {clock(botView.snap.stats.runSeconds)}{#if paused(botView.bot)}{" · paused"}{/if}{#if botView.gold != null}{" · "}<span class="priv">{fmt(botView.gold)}</span> gold/h{/if}{#if botView.snap.session}{" · "}<span class="priv">+{brief(botView.snap.session.gold)}</span> gold{/if}
          {:else if botView.idleFacts}
            {botView.idleFacts}
          {:else}
            &nbsp;
          {/if}
        </small>
      </div>
      <div class="acts">
        {#each botView.runBtns as cmd (cmd.route)}
          <CommandButton bot={botView.bot} command={cmd} />
        {/each}
        {#if botView.runBtns.length === 0 && botView.mayLoad && !botView.snap?.script.name}
          <button
            type="button"
            class="btn pri"
            data-key="picker"
            data-do="picker"
            onclick={() => void picker.openForBots([botView.bot.id], false)}
          >
            <Icon name="scripts" /><span>Choose a script</span>
          </button>
        {/if}
        {#if botView.showHold}
          <CommandButton
            bot={botView.bot}
            command={botView.snap?.manualHold ? MANUAL_RELEASE : MANUAL_HOLD}
            filled={Boolean(botView.snap?.manualHold)}
          />
        {/if}
      </div>
    {/if}
  </div>

  <div class="idx" id="botIndex" role="tablist" aria-label="Sections">
    {#if bot}
      {#each availableSections as [id, label] (id)}
        <button
          type="button"
          role="tab"
          id={`tab-${id}`}
          class={id}
          data-key={id}
          data-tab={id}
          aria-selected={id === activeSection}
          aria-controls="botBody"
          tabindex={id === activeSection ? 0 : -1}
          onclick={() => void router.openBot(bot.id, id)}
        >
          <Icon name={id} />
          <span>{label}</span>
        </button>
      {/each}
    {/if}
  </div>

  <div
    bind:this={bodyEl}
    class="bd"
    id="botBody"
    role="tabpanel"
    aria-labelledby={`tab-${activeSection}`}
    tabindex="-1"
  >
    {#if !bot}
      <div class="empty">
        <p>
          This bot is no longer available. It may have been removed, closed, or
          restarted.
        </p>
      </div>
    {:else}
      <div
        class={`section ${activeSection}`}
        data-key={`${bot.id} ${activeSection}`}
      >
        {#if answer}
          <p class={`answer${answer.bad ? " bad" : ""}`} role="status">
            {answer.text}
          </p>
        {/if}

        {#if activeSection === "overview"}
          <OverviewSection {bot} detail={detailForBot} />
        {:else if activeSection === "control"}
          <ControlSection {bot} />
        {:else if activeSection === "vault"}
          <VaultSection {bot} />
        {:else if activeSection === "scripts"}
          <ScriptsSection {bot} />
        {:else if activeSection === "chat"}
          <ChatSection {bot} />
        {:else}
          <LogSection {bot} detail={detailForBot} />
        {/if}
      </div>
    {/if}
  </div>
</section>

<div bind:this={switcherEl} class="menu switcher" id="switcher" popover="auto">
  {#each switcherBots as { item, label, kind } (item.id)}
    <button
      type="button"
      class="item"
      data-open={item.id}
      aria-current={bot?.id === item.id ? "true" : undefined}
      onclick={() => pickBotFromSwitcher(item.id)}
    >
      <b class="priv">{nameOf(item)}</b>
      <StateBadge {kind} text={label} />
    </button>
  {/each}
</div>

<div
  bind:this={botMenuEl}
  class="menu"
  id="botMenu"
  popover="auto"
  aria-label="More actions for this bot"
  onbeforetoggle={positionBotMenu}
>
  {#if bot}
    {#if canFocus}
      <button
        type="button"
        class="item"
        data-command={FOCUS.route}
        data-id={bot.id}
        onclick={() => runMenuCommand(bot, FOCUS, "Shown on PC.")}
      >
        <Icon name={FOCUS.icon ?? "focus"} /><span>{FOCUS.label}</span>
      </button>
    {/if}
    {#if canRestart}
      <button
        type="button"
        class="item"
        data-command={RESTART.route}
        data-id={bot.id}
        onclick={() => runMenuCommand(bot, RESTART, "Restarting.")}
      >
        <Icon name={RESTART.icon ?? "relog"} /><span>{RESTART.label}</span>
      </button>
    {/if}
    {#if canClose}
      <button
        type="button"
        class="item dan"
        data-command={CLOSE.route}
        data-id={bot.id}
        onclick={() => runMenuCommand(bot, CLOSE, "Closed.")}
      >
        <Icon name={CLOSE.icon ?? "x"} />
        <span>{bot.kind === "tab" ? "Close tab" : "Close client"}</span>
      </button>
    {/if}
    <button
      type="button"
      class="item"
      data-do="quiet-bot"
      onclick={() => toggleQuietFromMenu(bot)}
    >
      <Icon name={botMuted ? "bell" : "belloff"} />
      <span>{botMuted ? "Unmute notifications" : "Mute notifications"}</span>
    </button>
    {#if canForget}
      <button
        type="button"
        class="item dan"
        data-command={FORGET.route}
        data-id={bot.id}
        onclick={() => runMenuCommand(bot, FORGET, "")}
      >
        <Icon name={FORGET.icon ?? "trash"} /><span>{FORGET.label}</span>
      </button>
    {/if}
  {/if}
</div>
