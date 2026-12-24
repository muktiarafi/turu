<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import ConfirmDialog from "./components/ConfirmDialog.svelte";
  import DiagnosticsDialog from "./components/DiagnosticsDialog.svelte";
  import FillDialog from "./components/FillDialog.svelte";
  import Icon from "./components/Icon.svelte";
  import IconSprite from "./components/IconSprite.svelte";
  import KeyDialog from "./components/KeyDialog.svelte";
  import NotificationsDialog from "./components/NotificationsDialog.svelte";
  import ScriptPicker from "./components/ScriptPicker.svelte";
  import StartOptionsDialog from "./components/StartOptionsDialog.svelte";
  import ToastStack from "./components/ToastStack.svelte";
  import { HttpError, postHost } from "./lib/api";
  import { commands } from "./lib/commands.svelte";
  import { botsInSavedGroup } from "./lib/fleetViews";
  import { brief, clock, plural } from "./lib/format";
  import { launchStore } from "./lib/launch.svelte";
  import {
    goldPerHour,
    machineOf,
    scriptRuns,
    sectionsOf,
  } from "./lib/model";
  import { notify } from "./lib/notify.svelte";
  import { picker } from "./lib/picker.svelte";
  import { router } from "./lib/router.svelte";
  import { scriptOptions } from "./lib/scriptOptions.svelte";
  import { monitor, VIEWS } from "./lib/state.svelte";
  import type { BotSection, FleetPage, VaultTab } from "./lib/types";
  import BotWorkspace from "./views/bot/BotWorkspace.svelte";
  import BulkBar from "./views/fleet/BulkBar.svelte";
  import ButlerView from "./views/fleet/ButlerView.svelte";
  import LaunchView from "./views/fleet/LaunchView.svelte";
  import MachinesView from "./views/fleet/MachinesView.svelte";
  import NeedsBand from "./views/fleet/NeedsBand.svelte";
  import QueueView from "./views/fleet/QueueView.svelte";
  import RosterView from "./views/fleet/RosterView.svelte";

  const BASE_TITLE = "Turu Monitor & Control";

  const PLACE_TITLES: Readonly<Record<FleetPage, string>> = {
    bots: "Bots",
    launch: "Launch",
    queue: "Army Queue",
    butler: "Butler",
    machines: "Machines",
  };

  let fleetEl: HTMLElement | undefined = $state();
  let filterEl: HTMLInputElement | undefined = $state();
  let botBodyEl: HTMLDivElement | undefined = $state();
  let menuEl: HTMLDivElement | undefined = $state();
  let pickMenuBtnEl: HTMLButtonElement | undefined = $state();
  let pickMenuEl: HTMLDivElement | undefined = $state();
  let inlineKey = $state("");
  let lastUpdateFail = "";

  // Lifecycle: router + SSE stream ---------------------------------------------------------------
  onMount(() => {
    const unregisterLeaveGuard = router.registerBeforeLeave(async (from, to) => {
      const leaves =
        from.page === "bot" &&
        from.section === "scripts" &&
        (to.page !== "bot" || to.id !== from.id || to.section !== "scripts");
      if (leaves && scriptOptions.unsavedFor(from.id)) {
        const ok = await monitor.ask(
          "Leave without saving?",
          "Your Script Options changes haven't been saved yet.",
          "Leave",
          true,
        );
        if (!ok) return false;
        scriptOptions.discard();
      }
      return true;
    });
    const stopRouter = router.init({
      onKey: (key) => monitor.setKey(key),
      onPopState: () => picker.handlePopState(),
      onArrive: (to, from) => {
        if (from.page === "bots" && fleetEl) {
          router.listScrollTop = fleetEl.scrollTop;
        }
        void tick().then(() => {
          if (
            to.page === "bot" &&
            (from.page !== "bot" || from.id !== to.id)
          ) {
            if (botBodyEl) {
              botBodyEl.scrollTop = 0;
              if (from.page !== "bot") {
                botBodyEl.focus({ preventScroll: true });
              }
            }
          } else if (from.page === "bot" && to.page !== "bot") {
            const opener = [
              ...document.querySelectorAll<HTMLButtonElement>(
                "#list [data-open]",
              ),
            ].find((btn) => btn.dataset.open === from.id);
            (opener ?? fleetEl)?.focus({ preventScroll: true });
          }
          if (to.page !== from.page && to.page !== "bot" && fleetEl) {
            fleetEl.scrollTop =
              to.page === "bots" && from.page === "bot"
                ? Math.max(router.listScrollTop, fleetEl.scrollTop)
                : 0;
          }
        });
      },
    });
    // Handle reload if the browser restored a history entry with picker state.
    picker.handlePopState();
    const stopNotify = notify.init((id) => {
      if (id == null) {
        void router.go({ page: "machines" });
      } else {
        void router.openBot(id, "log");
      }
    });
    const stopStream = monitor.start();
    return () => {
      unregisterLeaveGuard();
      stopNotify();
      stopRouter();
      stopStream();
    };
  });

  // Derived layout states ------------------------------------------------------------------------
  let locked = $derived(monitor.link === "key");
  let bare = $derived(locked && !monitor.state);
  let onBot = $derived(
    router.place.page === "bot" && !bare && monitor.state != null,
  );
  let onBots = $derived(
    (router.place.page === "bots" || router.place.page === "bot") && !bare,
  );
  let activeFleetPage = $derived<FleetPage>(
    router.place.page === "bot" ? "bots" : router.place.page,
  );
  let stagePage = $derived(onBot ? "bot" : activeFleetPage);

  let openBot = $derived(
    router.place.page === "bot" ? monitor.byId(router.place.id) : undefined,
  );
  let activeBotSection = $derived.by<BotSection>(() => {
    const place = router.place;
    if (place.page !== "bot") return "overview";
    return sectionsOf(openBot, monitor.hostCapabilities).some(
      ([id]) => id === place.section,
    )
      ? place.section
      : "overview";
  });

  let bulkVisible = $derived(
    (monitor.picked.size > 0 || commands.job != null) &&
      onBots &&
      monitor.state != null,
  );

  // Sync document title & body attributes/classes ------------------------------------------------
  $effect(() => {
    document.title =
      monitor.troubleCount > 0
        ? `(${monitor.troubleCount}) ${BASE_TITLE}`
        : BASE_TITLE;
  });

  $effect(() => {
    document.body.classList.toggle("streamer", monitor.streamer);
    document.body.classList.toggle(
      "old",
      Boolean(monitor.state && monitor.link !== "live"),
    );
    document.body.classList.toggle(
      "selecting",
      monitor.selecting || monitor.picked.size > 0,
    );
    document.body.classList.toggle("bulking", bulkVisible);
    document.body.dataset.page = stagePage;
  });

  // Update failure notification watcher ----------------------------------------------------------
  $effect(() => {
    const upd = monitor.state?.update;
    const message =
      upd?.install?.state === "failed" ? (upd.install.message ?? "") : "";
    if (message && message !== lastUpdateFail) {
      lastUpdateFail = message;
      untrack(() => {
        monitor.note(`Update failed: ${message}`, "", "err");
        monitor.toast(`Update failed: ${message}`, { bad: true });
      });
    } else if (!message) {
      lastUpdateFail = "";
    }
  });

  // Scan incoming state & 1 s ticks for browser notifications (also when off, so old news never replays).
  $effect(() => {
    void monitor.state;
    void monitor.link;
    void monitor.nowPerf;
    void monitor.machineTroubles;
    untrack(() => notify.tell());
  });

  // Close visible browser notifications when Streamer Mode turns on.
  $effect(() => {
    if (monitor.streamer) {
      untrack(() => void notify.hide());
    }
  });

  $effect(() => {
    if (!onBots && pickMenuEl?.matches(":popover-open")) {
      pickMenuEl.hidePopover();
    }
  });

  // Top / bottom nav & summary -------------------------------------------------------------------
  let fleetPlaces = $derived<
    readonly {
      readonly id: FleetPage;
      readonly label: string;
      readonly icon: string;
      readonly count: string;
      readonly bad: boolean;
    }[]
  >([
    {
      id: "bots",
      label: "Bots",
      icon: "list",
      count: monitor.state ? String(monitor.bots.length) : "",
      bad: false,
    },
    { id: "launch", label: "Launch", icon: "launch", count: "", bad: false },
    {
      id: "queue",
      label: "Army Queue",
      icon: "queue",
      count: "",
      bad: false,
    },
    { id: "butler", label: "Butler", icon: "butler", count: "", bad: false },
    {
      id: "machines",
      label: "Machines",
      icon: "machine",
      count:
        monitor.machineTroubles.length > 0
          ? String(monitor.machineTroubles.length)
          : "",
      bad: true,
    },
  ]);

  let liveBots = $derived(monitor.bots.filter((b) => b.online));
  let fleetGoldPerHour = $derived(
    liveBots.reduce((sum, b) => sum + (goldPerHour(b) ?? 0), 0),
  );
  let fleetRunningCount = $derived(liveBots.filter(scriptRuns).length);

  let updateInfo = $derived(monitor.state?.update ?? null);
  let updateUrl = $derived(
    updateInfo && /^https:\/\//.test(updateInfo.url) ? updateInfo.url : "#/",
  );
  let canInstallUpdate = $derived(
    Boolean(updateInfo && monitor.allowControl && updateInfo.canInstall),
  );
  let busyInstall = $derived(
    monitor.sendingUpdate || updateInfo?.install?.state === "busy",
  );
  let busyInstallLabel = $derived(
    updateInfo?.install?.state === "busy" && updateInfo.install.message
      ? updateInfo.install.message
      : "Installing…",
  );

  // Quick-select menu helpers --------------------------------------------------------------------
  let allShownPicked = $derived(
    monitor.shownBots.length > 0 &&
      monitor.shownBots.every((b) => monitor.picked.has(b.id)),
  );

  let onlineMachineCounts = $derived(
    [...new Set(monitor.shownBots.filter((b) => b.online).map(machineOf))].map(
      (machineName) => ({
        machineName,
        count: monitor.shownBots.filter(
          (b) => b.online && machineOf(b) === machineName,
        ).length,
      }),
    ),
  );

  let savedGroupMatches = $derived(
    launchStore.savedGroups
      .map((group) => ({
        group,
        matched: botsInSavedGroup(
          group,
          launchStore.savedAccounts,
          monitor.shownBots,
        ),
      }))
      .filter((entry) => entry.matched.length > 0),
  );

  function positionPickMenu(event: ToggleEvent) {
    if (event.newState !== "open" || !pickMenuBtnEl || !pickMenuEl) return;
    launchStore.keepAccounts(false);
    const at = pickMenuBtnEl.getBoundingClientRect();
    pickMenuEl.style.maxHeight = `${Math.max(120, window.innerHeight - at.bottom - 16)}px`;
    pickMenuEl.style.top = `${at.bottom + 6}px`;
    pickMenuEl.style.left = `${Math.max(8, Math.min(at.left, window.innerWidth - 268))}px`;
    pickMenuEl.style.right = "auto";
  }

  function applyQuickPick(spec: string) {
    if (pickMenuEl?.matches(":popover-open")) pickMenuEl.hidePopover();
    if (spec === "none") {
      monitor.clearPicked();
      return;
    }
    if (spec === "all") {
      const allPicked = monitor.shownBots.every((b) => monitor.picked.has(b.id));
      for (const b of monitor.shownBots) monitor.setPicked(b.id, !allPicked);
      return;
    }
    if (spec.startsWith("machine:")) {
      const target = spec.slice("machine:".length);
      const matched = monitor.shownBots.filter(
        (b) => b.online && machineOf(b) === target,
      );
      const allPicked = matched.every((b) => monitor.picked.has(b.id));
      for (const b of matched) monitor.setPicked(b.id, !allPicked);
      return;
    }
    if (spec.startsWith("group:")) {
      const name = spec.slice("group:".length);
      const group = launchStore.savedGroups.find((g) => g.name === name);
      if (!group) return;
      const matched = botsInSavedGroup(
        group,
        launchStore.savedAccounts,
        monitor.shownBots,
      );
      const allPicked = matched.every((b) => monitor.picked.has(b.id));
      for (const b of matched) monitor.setPicked(b.id, !allPicked);
    }
  }

  function clearFilter() {
    monitor.filter = "";
    filterEl?.focus();
  }

  function togglePhoneSelect() {
    monitor.selecting = !monitor.selecting;
    if (!monitor.selecting) monitor.picked.clear();
  }

  function submitInlineKey(event: SubmitEvent) {
    event.preventDefault();
    if (!inlineKey.trim()) return;
    monitor.setKey(inlineKey);
    inlineKey = "";
  }

  function openKeyDialog() {
    if (menuEl?.matches(":popover-open")) menuEl.hidePopover();
    monitor.keyDialogOpen = true;
  }

  function openJournalDialog() {
    if (menuEl?.matches(":popover-open")) menuEl.hidePopover();
    monitor.journalDialogOpen = true;
  }

  async function installUpdate() {
    if (menuEl?.matches(":popover-open")) menuEl.hidePopover();
    const upd = updateInfo;
    if (
      !upd ||
      !upd.canInstall ||
      !monitor.allowControl ||
      monitor.sendingUpdate ||
      upd.install?.state === "busy"
    ) {
      return;
    }
    const running = monitor.bots.filter(
      (b) =>
        !b.machine &&
        b.online &&
        (scriptRuns(b) || b.snapshot?.script.scheduler),
    ).length;
    const body = running
      ? `Turu will download ${upd.version} and restart. ${plural(running, "running script or playlist")} on this machine will stop.`
      : `Turu will download ${upd.version} and restart. Bots on this machine will disconnect briefly.`;
    if (!(await monitor.ask(`Install Turu ${upd.version}?`, body, "Install update", false))) {
      return;
    }
    monitor.sendingUpdate = true;
    try {
      let reply;
      try {
        reply = await postHost(
          running ? "/api/host/update?stop=1" : "/api/host/update",
        );
      } catch (err) {
        if (
          err instanceof HttpError &&
          err.status === 409 &&
          err.body.code === "script_running"
        ) {
          monitor.sendingUpdate = false;
          const active = Number(err.body.runningScripts) || 1;
          const ok = await monitor.ask(
            `Stop running scripts and install ${upd.version}?`,
            `${plural(active, "running script or playlist")} started on this machine. Stop them and install the update?`,
            "Stop and install",
            true,
          );
          if (!ok) return;
          monitor.sendingUpdate = true;
          reply = await postHost("/api/host/update?stop=1");
        } else {
          throw err;
        }
      }
      const msg = reply?.updating
        ? `Update started: ${reply.updating}`
        : `Installing Turu ${upd.version}…`;
      monitor.note(
        `Install update ${upd.version}: ${reply?.updating || "started"}`,
        "",
        "cmd",
      );
      monitor.toast(msg);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`Install update ${upd.version}: ${message}`, "", "err");
      monitor.toast(message, { bad: true });
    } finally {
      monitor.sendingUpdate = false;
    }
  }

  function handleNavClick(event: MouseEvent, page: FleetPage) {
    event.preventDefault();
    void router.go({ page });
  }

  // Global keyboard navigation -------------------------------------------------------------------
  function handleKeydown(event: KeyboardEvent) {
    if (
      event.defaultPrevented ||
      document.querySelector("dialog[open]") ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey
    ) {
      return;
    }
    const target = event.target as HTMLElement | null;
    const typing = target?.closest(
      "input:not([type=checkbox]), select, textarea",
    ) as HTMLElement | null;

    if (event.key === "Escape" && typing) {
      typing.blur();
      return;
    }
    if (
      event.key === "Escape" &&
      router.place.page === "bot" &&
      !document.querySelector(":popover-open")
    ) {
      void router.closeBot();
      return;
    }
    if (
      event.key === "/" &&
      !typing &&
      onBots &&
      monitor.bots.length > 0 &&
      filterEl
    ) {
      event.preventDefault();
      filterEl.focus();
      return;
    }
    if (typing) return;

    const delta =
      event.key === "ArrowDown" || event.key === "ArrowRight"
        ? 1
        : event.key === "ArrowUp" || event.key === "ArrowLeft"
          ? -1
          : 0;
    if (delta === 0) return;

    for (const [menuId, btnId] of [
      ["bulkMore", "bulkMoreButton"],
      ["botMenu", "botMenuBtn"],
      ["pickMenu", "pickMenuBtn"],
    ] as const) {
      const pop = document.getElementById(menuId);
      const item = target?.closest<HTMLElement>(`#${menuId} .item`);
      const opens = target?.id === btnId && pop?.matches(":popover-open");
      if (item || opens) {
        const items = [
          ...document.querySelectorAll<HTMLElement>(`#${menuId} .item`),
        ];
        if (items.length === 0) return;
        event.preventDefault();
        const nextIdx = item
          ? (items.indexOf(item) + delta + items.length) % items.length
          : delta > 0
            ? 0
            : items.length - 1;
        items[nextIdx]?.focus();
        return;
      }
    }

    const tab = target?.closest<HTMLElement>("[role=tab]");
    const rowBtn = target?.closest<HTMLElement>("#list [data-open]");
    if (tab) {
      const list = tab.closest("[role=tablist]");
      if (!list) return;
      const all = [...list.querySelectorAll<HTMLElement>("[role=tab]")];
      if (all.length === 0) return;
      event.preventDefault();
      const next = all[(all.indexOf(tab) + delta + all.length) % all.length];
      next?.focus();
      const nextVaultTab = next?.dataset.vaultTab as VaultTab | undefined;
      if (nextVaultTab) {
        monitor.botLook.vaultTab = nextVaultTab;
        return;
      }
      const nextScriptsTab = next?.dataset.scriptsTab as
        | "script"
        | "playlist"
        | undefined;
      if (nextScriptsTab) {
        monitor.botLook.scriptsTab = nextScriptsTab;
        return;
      }
      const nextTab = next?.dataset.tab as BotSection | undefined;
      if (nextTab && router.place.page === "bot") {
        void router.openBot(router.place.id, nextTab);
      }
      return;
    }
    if (rowBtn && (event.key === "ArrowUp" || event.key === "ArrowDown")) {
      const all = [
        ...document.querySelectorAll<HTMLElement>("#list [data-open]"),
      ];
      if (all.length === 0) return;
      event.preventDefault();
      const next =
        all[(all.indexOf(rowBtn) + delta + all.length) % all.length];
      next?.focus();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<IconSprite />

<header class="top">
  <img class="logo" src="/assets/icon.svg" alt="" width="28" height="28" />
  <h1 class="brand">Turu Monitor &amp; Control</h1>
  <div class="place">
    <b id="placeName">{PLACE_TITLES[activeFleetPage]}</b>
    <span id="placeSum">
      {#if monitor.state}
        {#if liveBots.length > 0}
          {fleetRunningCount} of {liveBots.length} running · <span class="priv">{brief(fleetGoldPerHour)}</span> gold/h
        {:else}
          No bots online
        {/if}
      {/if}
    </span>
  </div>
  <nav class="places" id="places" aria-label="Turu">
    {#each fleetPlaces as item (item.id)}
      <a
        href={item.id === "bots" ? "#/" : `#/${item.id}`}
        data-go={item.id}
        aria-current={item.id === activeFleetPage ? "page" : undefined}
        onclick={(e) => handleNavClick(e, item.id)}
      >
        <Icon name={item.icon} />
        <span>{item.label}</span>
        {#if item.count}
          <em class={item.bad ? "bad" : undefined}>{item.count}</em>
        {/if}
      </a>
    {/each}
  </nav>
  <span class="live" id="live" role="status">
    {#if monitor.link === "connecting"}
      Connecting
    {:else if monitor.link === "lost"}
      Reconnecting{#if monitor.state}<span aria-hidden="true">, updated {clock((monitor.nowPerf - monitor.heard) / 1000)} ago</span>{/if}
    {:else if monitor.link === "key"}
      Key needed
    {/if}
  </span>
  <span id="update">
    {#if updateInfo}
      <span class="update-wrap">
        <a class="chip" href={updateUrl} target="_blank" rel="noopener">
          Update to {updateInfo.version}
        </a>
        {#if canInstallUpdate}
          {#if busyInstall}
            <span class="chip chip-busy" role="status">{busyInstallLabel}</span>
          {:else}
            <button
              type="button"
              class="chip chip-act"
              data-do="install-update"
              onclick={() => void installUpdate()}
            >
              <Icon name="download" /><span>Install update</span>
            </button>
          {/if}
        {/if}
      </span>
    {/if}
  </span>
  <button
    class="btn sq onbar"
    id="streamer"
    type="button"
    aria-pressed={monitor.streamer}
    title="Streamer mode: blur names, gold, and room numbers"
    aria-label="Streamer mode"
    onclick={() => monitor.setStreamer(!monitor.streamer)}
  >
    <Icon name={monitor.streamer ? "eyeoff" : "eye"} />
  </button>
  <button
    class="btn sq onbar"
    id="notify"
    type="button"
    data-do="notify"
    aria-haspopup="dialog"
    aria-label={`Notifications, ${notify.telling ? "on" : "off"}`}
    onclick={() => notify.openPanel()}
  >
    <Icon name={notify.telling ? "bell" : "belloff"} />
  </button>
  <button
    class="btn sq onbar"
    type="button"
    popovertarget="menu"
    aria-label="Menu"
  >
    <Icon name="more" />
  </button>
</header>

<div
  class="stage"
  id="stage"
  data-page={stagePage}
  data-section={onBot ? activeBotSection : undefined}
>
  <main bind:this={fleetEl} id="fleet" tabindex="-1">
    <div id="notice">
      {#if locked}
        <section class="sheet empty">
          <h2>{monitor.key ? "Invalid monitor key" : "Monitor key required"}</h2>
          <p>
            {monitor.key
              ? "This key didn't match, or Turu generated a new one."
              : "Enter the monitor key to connect from this device."}
            {" "}Copy it in Turu under Options › Application › Monitor &amp; Control
            (Copy Link or Copy Key).
          </p>
          <form id="keyForm" class="fields" onsubmit={submitInlineKey}>
            <label>
              Monitor key
              <input
                type="password"
                name="key"
                bind:value={inlineKey}
                autocomplete="off"
                required
              />
            </label>
            <button class="btn pri">Connect</button>
          </form>
        </section>
      {/if}
    </div>

    <div id="needs" hidden={!onBots}>
      {#if onBots}
        <NeedsBand />
      {/if}
    </div>

    <div class="tools" id="tools" hidden={!onBots || monitor.bots.length === 0}>
      <label class="search">
        <Icon name="search" />
        <span class="sr">Filter bots</span>
        <input
          bind:this={filterEl}
          type="search"
          id="filter"
          bind:value={monitor.filter}
          placeholder="Filter bots, scripts, maps"
          autocomplete="off"
          spellcheck="false"
        />
      </label>
      <button
        class="btn only-phone"
        type="button"
        id="select"
        aria-pressed={monitor.selecting}
        onclick={togglePhoneSelect}
      >
        {monitor.selecting ? "Done" : "Select"}
      </button>
      <button
        bind:this={pickMenuBtnEl}
        class="btn"
        type="button"
        id="pickMenuBtn"
        popovertarget="pickMenu"
      >
        <span>Select</span><Icon name="down" />
      </button>
      <div class="seg" id="views" role="group" aria-label="Show">
        {#each VIEWS as [id, label] (id)}
          <button
            type="button"
            data-view={id}
            aria-pressed={id === monitor.view}
            onclick={() => monitor.setView(id)}
          >
            {label}
          </button>
        {/each}
      </div>
    </div>

    <div id="list" hidden={!onBots}>
      {#if onBots}
        <RosterView
          openId={onBot && router.place.page === "bot" ? router.place.id : null}
          onClearFilter={clearFilter}
        />
      {/if}
    </div>

    <div id="launch" hidden={router.place.page !== "launch" || bare}>
      {#if router.place.page === "launch" && !bare}
        <LaunchView />
      {/if}
    </div>

    <div id="queue" hidden={router.place.page !== "queue" || bare}>
      {#if router.place.page === "queue" && !bare}
        <QueueView />
      {/if}
    </div>

    <div id="butler" hidden={router.place.page !== "butler" || bare}>
      {#if router.place.page === "butler" && !bare}
        <ButlerView />
      {/if}
    </div>

    <div id="machines" hidden={router.place.page !== "machines" || bare}>
      {#if router.place.page === "machines" && !bare}
        <MachinesView />
      {/if}
    </div>
  </main>

  {#if onBot}
    <BotWorkspace
      bot={openBot}
      section={activeBotSection}
      bind:bodyEl={botBodyEl}
    />
  {/if}
</div>

<nav class="places low" id="placesLow" aria-label="Turu">
  {#each fleetPlaces as item (item.id)}
    <a
      href={item.id === "bots" ? "#/" : `#/${item.id}`}
      data-go={item.id}
      aria-current={item.id === activeFleetPage ? "page" : undefined}
      onclick={(e) => handleNavClick(e, item.id)}
    >
      <Icon name={item.icon} />
      <span>{item.label}</span>
      {#if item.count}
        <em class={item.bad ? "bad" : undefined}>{item.count}</em>
      {/if}
    </a>
  {/each}
</nav>

<BulkBar visible={bulkVisible} />
<ToastStack />

<div bind:this={menuEl} class="menu" id="menu" popover="auto">
  <div id="menuUpdate">
    {#if updateInfo}
      <a class="item" href={updateUrl} target="_blank" rel="noopener">
        <Icon name="download" /><span>Update to {updateInfo.version}</span>
      </a>
      {#if canInstallUpdate}
        <button
          type="button"
          class="item"
          data-do="install-update"
          disabled={busyInstall}
          onclick={() => void installUpdate()}
        >
          <Icon name="download" />
          <span>{busyInstall ? busyInstallLabel : "Install update"}</span>
        </button>
      {/if}
    {/if}
  </div>
  <button
    type="button"
    class="item"
    data-do="key"
    onclick={openKeyDialog}
  >
    <Icon name="key" />Monitor key
  </button>
  <button
    type="button"
    class="item"
    data-do="journal"
    onclick={openJournalDialog}
  >
    <Icon name="log" />Recent commands
  </button>
  <p id="about">
    {monitor.state
      ? `Turu ${monitor.state.version}, up ${clock(monitor.state.uptimeSeconds)}`
      : ""}
  </p>
</div>

<div
  bind:this={pickMenuEl}
  class="menu"
  id="pickMenu"
  popover="auto"
  aria-label="Quick select bots"
  onbeforetoggle={positionPickMenu}
>
  {#if monitor.shownBots.length === 0}
    <p>No bots to select.</p>
  {:else}
    <button
      type="button"
      class="item"
      data-pick-quick="all"
      onclick={() => applyQuickPick("all")}
    >
      <Icon name="check" />
      <span>{allShownPicked ? "Deselect all" : "Select all"}</span>
      <em>{monitor.shownBots.length}</em>
    </button>
    {#if onlineMachineCounts.length > 1}
      {#each onlineMachineCounts as { machineName, count } (machineName)}
        <button
          type="button"
          class="item"
          data-pick-quick={`machine:${machineName}`}
          onclick={() => applyQuickPick(`machine:${machineName}`)}
        >
          <Icon name="machine" />
          <span>{machineName}</span>
          <em>{count}</em>
        </button>
      {/each}
    {/if}
    {#each savedGroupMatches as { group, matched } (group.name.toLowerCase())}
      <button
        type="button"
        class="item"
        data-pick-quick={`group:${group.name}`}
        onclick={() => applyQuickPick(`group:${group.name}`)}
      >
        <Icon name="launch" />
        <span>Group: {group.name}</span>
        <em>{matched.length}</em>
      </button>
    {/each}
    {#if monitor.picked.size > 0}
      <button
        type="button"
        class="item"
        data-pick-quick="none"
        onclick={() => applyQuickPick("none")}
      >
        <Icon name="x" />
        <span>Clear selection</span>
        <em>{monitor.picked.size}</em>
      </button>
    {/if}
  {/if}
</div>

<ScriptPicker />
<KeyDialog />
<NotificationsDialog />
<ConfirmDialog />
<FillDialog />
<StartOptionsDialog />
<DiagnosticsDialog />
