<script lang="ts">
  import { tick, untrack } from "svelte";
  import { commands, SLOW_MS } from "../lib/commands.svelte";
  import { plural, span } from "../lib/format";
  import { can, machineOf, nameOf } from "../lib/model";
  import { picker } from "../lib/picker.svelte";
  import {
    cleanScriptText,
    cleanStringList,
    folderLabel,
    formatBytes,
    formatScriptDay,
    isScriptLoadedOnBot,
    PICKER_SHOW,
    PICKER_TYPING_MS,
    SCRIPT_STATUS_LABELS,
    scriptLoadRoute,
    scriptStatusNote,
    scriptTitle,
  } from "../lib/pickerHelpers";
  import { monitor } from "../lib/state.svelte";
  import type { PickerSort, ScriptListItem } from "../lib/types";
  import Icon from "./Icon.svelte";
  import Who from "./Who.svelte";

  let dialogEl: HTMLDialogElement | undefined = $state();
  let searchInputEl: HTMLInputElement | undefined = $state();
  let listEl: HTMLDivElement | undefined = $state();

  let searchInput = $state("");
  let typingTimer: ReturnType<typeof setTimeout> | null = null;

  let session = $derived(picker.session);
  let targets = $derived(picker.targets);
  let sourceId = $derived(picker.sourceId);
  let machines = $derived(picker.machines);

  // Open / close native modal dialog cleanly when picker session changes -------------------------
  $effect(() => {
    const open = picker.isOpen;
    if (!dialogEl) return;
    if (open && !dialogEl.open) {
      untrack(() => {
        searchInput = picker.q;
      });
      dialogEl.showModal();
      void tick().then(() => {
        const coarse =
          typeof window !== "undefined" &&
          window.matchMedia("(pointer: coarse)").matches;
        (coarse ? dialogEl : searchInputEl)?.focus();
      });
    } else if (!open && dialogEl.open) {
      dialogEl.close();
    }
  });

  // Reset list scroll when a fresh search finishes -----------------------------------------------
  $effect(() => {
    const resetTick = session?.scrollResetTick;
    if (resetTick != null && listEl) {
      listEl.scrollTop = 0;
    }
  });

  // Auto-load next page if list does not fill the scroll viewport yet ----------------------------
  $effect(() => {
    const rowCount = session?.rows?.length ?? 0;
    const searching = session?.searching ?? false;
    const failed = session?.failed ?? "";
    const more = picker.hasMore;
    if (rowCount > 0 && !searching && !failed && more) {
      void tick().then(() => checkNearBottom());
    }
  });

  // Focus the confirmation button when an inline stop-confirmation opens -------------------------
  $effect(() => {
    const question = session?.question;
    if (question) {
      void tick().then(() => {
        dialogEl
          ?.querySelector<HTMLButtonElement>('[data-do="picker-sure"]')
          ?.focus();
      });
    }
  });

  // Clear debounce timer when picker unmounts or closes ------------------------------------------
  $effect(() => {
    if (!picker.isOpen && typingTimer != null) {
      clearTimeout(typingTimer);
      typingTimer = null;
    }
    return () => {
      if (typingTimer != null) {
        clearTimeout(typingTimer);
        typingTimer = null;
      }
    };
  });

  // Derived view values --------------------------------------------------------------------------
  let folders = $derived.by<string[]>(() => {
    if (!session) return [];
    return session.categories.length > 0 || !picker.category
      ? session.categories
      : [picker.category];
  });

  let sourceBot = $derived(sourceId ? monitor.byId(sourceId) : undefined);

  let mayRefresh = $derived.by<boolean>(() => {
    if (!session) return false;
    if (sourceId) {
      return Boolean(
        sourceBot?.online &&
          can(sourceBot, "scriptLoad", monitor.hostCapabilities) &&
          !monitor.readOnlyOf(sourceBot),
      );
    }
    return monitor.allowControl;
  });

  let busyRefresh = $derived<boolean>(
    Boolean(
      session?.refreshing ||
        (sourceBot &&
          commands.sentAt(sourceBot.id, "/scripts/refresh") != null),
    ),
  );

  let fetchedAge = $derived<string>(
    session?.fetched && monitor.state
      ? span(monitor.state.now - session.fetched)
      : "",
  );

  let sourceMachineLabel = $derived<string>(
    machines.length > 1
      ? ` on ${machineOf(sourceBot ?? { machine: null })}`
      : "",
  );

  let cannot = $derived(picker.cannotReason());

  let firstTabIndex = $derived.by<number>(() => {
    if (!session?.rows) return 0;
    const idx = session.rows.findIndex(
      (s) => s.path === session.chosen?.path,
    );
    return Math.max(0, idx);
  });

  let questionInfo = $derived.by(() => {
    if (!session || session.custom || !session.question || !session.chosen) {
      return null;
    }
    const list = picker.busyTargets(session.question);
    const start = session.question === "start";
    const then = start ? "start" : "load";
    const chosenName = scriptTitle(session.chosen);
    return { list, start, then, chosenName };
  });

  let isAsking = $derived<boolean>(
    Boolean(
      session &&
        !session.custom &&
        session.question &&
        session.chosen &&
        !cannot,
    ),
  );

  let rowItems = $derived.by(() => {
    if (!session?.rows) return [];
    const chosenPath = session.chosen?.path ?? null;
    return session.rows.map((item, idx) => {
      const isChosen = item.path === chosenPath;
      return {
        item,
        idx,
        isChosen,
        title: scriptTitle(item),
        statusText: rowStatusText(item),
        meta: rowMeta(item),
        detail: isChosen ? detailsOf(item) : null,
      };
    });
  });

  let footActions = $derived.by(() => {
    const chosen = session?.chosen ?? null;
    if (!session || session.custom || !chosen) return null;
    const b = targets[0];
    const loadSent = actionSentAt("load", chosen.path);
    const startSent = actionSentAt("start", chosen.path);
    return {
      chosen,
      bot: b,
      loadSent,
      startSent,
      loadSlow: loadSent != null && monitor.nowPerf - loadSent > SLOW_MS,
      startSlow: startSent != null && monitor.nowPerf - startSent > SLOW_MS,
    };
  });

  // Event handlers -------------------------------------------------------------------------------
  function handleDialogClose() {
    if (typingTimer != null) {
      clearTimeout(typingTimer);
      typingTimer = null;
    }
    picker.closed();
  }

  function handleDialogCancel(event: Event) {
    if (session?.question) {
      event.preventDefault();
      cancelQuestion();
    }
  }

  function handleDialogClick(event: MouseEvent) {
    if (event.target === dialogEl && dialogEl) {
      const rect = dialogEl.getBoundingClientRect();
      if (event.clientX < rect.left) {
        dialogEl.close();
      }
    }
  }

  function handleSearchInput(event: Event) {
    const value = (event.currentTarget as HTMLInputElement).value;
    searchInput = value;
    if (typingTimer != null) clearTimeout(typingTimer);
    typingTimer = setTimeout(() => {
      typingTimer = null;
      if (picker.isOpen) picker.setQuery(value.trim());
    }, PICKER_TYPING_MS);
  }

  function handleSortChange(event: Event) {
    const value = (event.currentTarget as HTMLSelectElement)
      .value as PickerSort;
    picker.setSort(value);
  }

  function clearSearchAndFilters() {
    if (typingTimer != null) {
      clearTimeout(typingTimer);
      typingTimer = null;
    }
    searchInput = "";
    picker.clearFilters();
    searchInputEl?.focus();
  }

  function checkNearBottom() {
    if (
      !listEl ||
      !session ||
      !picker.hasMore ||
      session.searching ||
      session.failed
    ) {
      return;
    }
    if (
      listEl.scrollHeight - listEl.scrollTop - listEl.clientHeight <
      600
    ) {
      void picker.search(true);
    }
  }

  function selectScript(item: ScriptListItem, buttonEl: HTMLButtonElement) {
    if (!session || session.sending) return;
    if (item.path === session.chosen?.path) return;
    picker.choose(item);
    void tick().then(() => {
      buttonEl.scrollIntoView({ block: "nearest" });
    });
  }

  function cancelQuestion() {
    const was = picker.cancelQuestion();
    if (was) {
      void tick().then(() => {
        dialogEl
          ?.querySelector<HTMLButtonElement>(`[data-do="picker-${was}"]`)
          ?.focus();
      });
    }
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const inSearch = event.target === searchInputEl;
    if (event.key === "Escape" && session?.question) {
      event.preventDefault();
      cancelQuestion();
      return;
    }
    if (event.key === "/" && !inSearch) {
      event.preventDefault();
      searchInputEl?.focus();
      return;
    }
    if (!listEl) return;
    const rows = [
      ...listEl.querySelectorAll<HTMLButtonElement>("[data-script]"),
    ];
    const at = rows.indexOf(event.target as HTMLButtonElement);
    if ((!inSearch && at < 0) || rows.length === 0) return;

    let to: number | null = null;
    if (event.key === "ArrowDown") to = at + 1;
    else if (event.key === "ArrowUp") to = at - 1;
    else if (event.key === "Home" && !inSearch) to = 0;
    else if (event.key === "End" && !inSearch) to = rows.length - 1;
    else if (event.key === "Enter" && inSearch) to = 0;

    if (to == null) return;
    event.preventDefault();
    if (to < 0) {
      if (!inSearch) searchInputEl?.focus();
      return;
    }
    rows[Math.min(to, rows.length - 1)]?.focus();
  }

  function actionSentAt(what: "load" | "start", path: string): number | null {
    if (!session || session.sending !== what) return null;
    const b = targets[0];
    if (!b) return session.sendingAt;
    const primary = commands.sentAt(b.id, scriptLoadRoute(what, path, false));
    if (primary != null) return primary;
    if (what === "start") {
      const loadSent = commands.sentAt(
        b.id,
        scriptLoadRoute("load", path, false),
      );
      if (loadSent != null) return loadSent;
    }
    return session.sendingAt;
  }

  function rowMeta(item: ScriptListItem): string {
    return [
      item.path,
      item.size ? formatBytes(item.size) : "",
      item.updated ? `changed ${formatScriptDay(item.updated)}` : "",
    ]
      .filter(Boolean)
      .join(" · ");
  }

  function rowStatusText(item: ScriptListItem): string {
    const loadedNow =
      session && !session.many && !session.custom
        ? isScriptLoadedOnBot(item.path, targets[0])
        : false;
    const statusLabel = SCRIPT_STATUS_LABELS.get(item.status) ?? "";
    return [loadedNow ? "Loaded now" : "", statusLabel]
      .filter(Boolean)
      .join(" · ");
  }

  function detailsOf(item: ScriptListItem) {
    const read = session?.details.get(item.path) ?? null;
    const says = cleanScriptText(read?.description) || item.description;
    const maps = cleanStringList(read?.maps);
    const depsCount = cleanStringList(read?.deps).length;
    const status = cleanScriptText(read?.status) || item.status;
    const machineName = machineOf(targets[0] ?? { machine: null });
    const note = scriptStatusNote(
      status,
      depsCount,
      machines.length > 1,
      machineName,
    );
    return { says, maps, note };
  }
</script>

<dialog
  bind:this={dialogEl}
  id="picker"
  class="picker"
  data-section={session?.section ?? "scripts"}
  tabindex="-1"
  aria-labelledby="pickerTitle"
  onclose={handleDialogClose}
  oncancel={handleDialogCancel}
  onclick={handleDialogClick}
  onkeydown={handleKeydown}
>
  <header class="hd">
    <div class="who">
      <h2 id="pickerTitle">Choose a script</h2>
      <p id="pickerFor">
        {#if session?.custom}
          {#each session.custom.forFragments as part, idx (idx)}
            {#if part.priv}
              <Who name={part.text} />
            {:else}
              {part.text}
            {/if}
          {/each}
        {:else if session?.many}
          for {plural(targets.length, "bot")}: {#each targets as b, idx (b.id)}{#if idx > 0}{", "}{/if}<Who name={nameOf(b)} />{/each}
        {:else if targets[0]}
          for <Who name={nameOf(targets[0])} /> on {machineOf(targets[0])}
        {:else if session}
          Bot not found.
        {/if}
      </p>
    </div>
    <button
      type="button"
      class="btn sq"
      data-do="picker-close"
      aria-label="Close"
      onclick={() => dialogEl?.close()}
    >
      <Icon name="x" />
    </button>
  </header>

  <div class="find">
    <label class="search">
      <Icon name="search" />
      <span class="sr">Search scripts</span>
      <input
        bind:this={searchInputEl}
        type="search"
        id="pickerSearch"
        value={searchInput}
        placeholder="Search scripts"
        autocomplete="off"
        autocapitalize="none"
        spellcheck="false"
        enterkeyhint="search"
        oninput={handleSearchInput}
      />
    </label>
    <label class="order">
      <span class="sr">Order</span>
      <select id="pickerSort" value={picker.sort} onchange={handleSortChange}>
        <option value="name">By name</option>
        <option value="updated">Newest first</option>
        <option value="size">Largest first</option>
      </select>
    </label>
    <div class="seg" id="pickerShow" role="group" aria-label="Show">
      {#each PICKER_SHOW as [id, label] (id)}
        <button
          type="button"
          data-picker-show={id}
          aria-pressed={id === picker.status}
          onclick={() => picker.setStatus(id)}
        >
          {label}
        </button>
      {/each}
    </div>
    <div
      class="chips"
      id="pickerFolders"
      role="group"
      aria-label="Folder"
      hidden={folders.length === 0}
    >
      {#if folders.length > 0}
        <button
          type="button"
          data-picker-folder=""
          aria-pressed={picker.category === ""}
          onclick={() => picker.setCategory("")}
        >
          All folders
        </button>
        {#each folders as f (f)}
          <button
            type="button"
            data-picker-folder={f}
            aria-pressed={picker.category === f}
            onclick={() => picker.setCategory(f)}
          >
            {folderLabel(f)}
          </button>
        {/each}
      {/if}
    </div>
    <div class="count" id="pickerCount">
      {#if session}
        <span role="status">
          {#if session.stale}
            <span class="bad">Couldn't refresh list: {session.stale}</span>
          {:else if session.rows}
            {plural(session.matched, "script")}
          {/if}
        </span>
        {#if fetchedAge}
          <span>Updated{sourceMachineLabel} {fetchedAge} ago</span>
        {/if}
        {#if mayRefresh}
          <button
            type="button"
            class="btn quietly"
            data-do="picker-refresh"
            aria-busy={busyRefresh ? "true" : undefined}
            onclick={() => {
              if (!busyRefresh) void picker.refresh();
            }}
          >
            <Icon name="relog" /><span>Refresh list</span>
          </button>
        {/if}
      {/if}
    </div>
  </div>

  <div
    bind:this={listEl}
    class="found"
    id="pickerList"
    aria-busy={session?.searching ? "true" : undefined}
    onscroll={checkNearBottom}
  >
    {#if session}
      {#if !session.rows}
        {#if session.failed}
          <div class="empty">
            <h3>Couldn't load scripts</h3>
            <p>{session.failed}</p>
            <button
              type="button"
              class="btn"
              data-do="picker-again"
              onclick={() => void picker.search(session.failedMore)}
            >
              Try again
            </button>
          </div>
        {:else}
          <div class="waiting" role="status" aria-label="Loading scripts">
            {#each [0, 1, 2, 3, 4, 5, 6] as idx (idx)}
              <p><i></i><i></i></p>
            {/each}
          </div>
        {/if}
      {:else if session.rows.length === 0}
        {#if session.failed}
          <div class="empty">
            <h3>Couldn't load scripts</h3>
            <p>{session.failed}</p>
            <button
              type="button"
              class="btn"
              data-do="picker-again"
              onclick={() => void picker.search(session.failedMore)}
            >
              Try again
            </button>
          </div>
        {:else if picker.q || picker.status || picker.category}
          <div class="empty">
            <h3>No matching scripts</h3>
            <p>
              {picker.status === "outdated" && !picker.q && !picker.category
                ? "All downloaded scripts are up to date."
                : "Search checks names, descriptions, tags, and folders."}
            </p>
            <button
              type="button"
              class="btn"
              data-do="picker-clear"
              onclick={clearSearchAndFilters}
            >
              Clear search and filters
            </button>
          </div>
        {:else}
          <div class="empty">
            <h3>No scripts available</h3>
            <p>
              The script index hasn't been fetched yet. Click Refresh list to
              try again.
            </p>
          </div>
        {/if}
      {:else}
        <ul>
          {#each rowItems as row (row.item.path)}
            <li data-key={row.item.path} class={row.isChosen ? "chosen" : undefined}>
              <button
                type="button"
                data-script={row.idx}
                aria-pressed={row.isChosen}
                tabindex={row.idx === firstTabIndex ? 0 : -1}
                onclick={(e) => selectScript(row.item, e.currentTarget)}
              >
                <b>{row.title}</b>
                <em>{row.statusText}</em>
                {#if row.item.description && !row.isChosen}
                  <span>{row.item.description}</span>
                {/if}
                <small>{row.meta}</small>
              </button>
              {#if row.detail}
                <div class="more">
                  {#if row.detail.says}
                    <p>{row.detail.says}</p>
                  {/if}
                  {#if row.detail.maps.length > 0}
                    <p class="quiet">
                      Maps: {row.detail.maps.slice(0, 12).join(", ")}{#if row.detail.maps.length > 12}{` and ${row.detail.maps.length - 12} more`}{/if}
                    </p>
                  {/if}
                  {#if row.detail.note}
                    <p class="quiet">{row.detail.note}</p>
                  {/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
        {#if session.failed}
          <div class="empty">
            <h3>Couldn't load scripts</h3>
            <p>{session.failed}</p>
            <button
              type="button"
              class="btn"
              data-do="picker-again"
              onclick={() => void picker.search(session.failedMore)}
            >
              Try again
            </button>
          </div>
        {:else if picker.hasMore}
          <button
            type="button"
            class="btn"
            data-do="picker-more"
            aria-busy={session.more ? "true" : undefined}
            onclick={() => {
              if (!session.more) void picker.search(true);
            }}
          >
            <span>Show more</span>
          </button>
        {/if}
      {/if}
    {/if}
  </div>

  <footer id="pickerFoot" class={isAsking ? "asking" : undefined}>
    {#if session}
      {#if session.custom}
        {#if cannot}
          <p role="status">{cannot}</p>
        {:else if !session.chosen}
          <p class="quiet">Choose a script from the list.</p>
        {:else}
          <p>
            {#if session.problem}
              <span class="bad" role="alert">{session.problem}</span>
            {:else}
              <b>{scriptTitle(session.chosen)}</b>
            {/if}
          </p>
          <div class="acts">
            <button
              type="button"
              class="btn pri"
              data-do="picker-choose"
              aria-busy={session.sending ? "true" : undefined}
              onclick={() => {
                if (!session.sending) void picker.pickCustom();
              }}
            >
              <Icon name="scripts" /><span>{session.custom.actionLabel}</span>
            </button>
          </div>
        {/if}
      {:else if cannot}
        <p role="status">{cannot}</p>
      {:else if !session.chosen}
        <p class="quiet">
          Choose a script to load it{#if session.many}{` on ${plural(targets.length, "bot")}`}{/if}.
        </p>
      {:else if questionInfo}
        <p role="status">
          {#if questionInfo.list.length === 1}
            {#if session.many}
              <Who name={nameOf(questionInfo.list[0])} /> runs
            {:else}
              It's running
            {/if}
            {" "}
            {questionInfo.list[0].snapshot?.script.running
              ? (questionInfo.list[0].snapshot.script.name ?? "a script")
              : (questionInfo.list[0].snapshot?.auto ?? "a script")}.
          {:else if questionInfo.list.length > 1}
            {questionInfo.list.length === targets.length
              ? questionInfo.list.length === 2
                ? "Both"
                : `All ${questionInfo.list.length}`
              : `${questionInfo.list.length} of the ${targets.length}`} bots are
            running something.
          {:else}
            It has stopped since.
          {/if}
          {" "}
          {#if questionInfo.list.length > 0}
            Stop {questionInfo.list.length > 1 ? "them" : "it"} and {questionInfo.then}
            {" "}{questionInfo.chosenName}?
          {:else}
            {questionInfo.start ? "Start" : "Load"} {questionInfo.chosenName}?
          {/if}
        </p>
        <div class="acts">
          <button
            type="button"
            class="btn"
            data-do="picker-cancel"
            onclick={cancelQuestion}
          >
            Cancel
          </button>
          <button
            type="button"
            class="btn pri"
            data-do="picker-sure"
            onclick={() => {
              if (session.question) void picker.go(session.question, true);
            }}
          >
            {questionInfo.list.length > 0
              ? `Stop and ${questionInfo.then}`
              : questionInfo.start
                ? "Start"
                : "Load"}
          </button>
        </div>
      {:else if footActions}
        <p>
          {#if session.problem}
            <span class="bad" role="alert">{session.problem}</span>
          {:else}
            <b>{scriptTitle(footActions.chosen)}</b>{#if session.many}{` on ${plural(targets.length, "bot")}`}{/if}
          {/if}
        </p>
        <div class="acts">
          <button
            type="button"
            class="btn"
            data-do="picker-load"
            aria-busy={footActions.loadSent != null ? "true" : undefined}
            disabled={footActions.loadSent == null && session.sending != null}
            onclick={() => {
              if (!session.sending) void picker.go("load");
            }}
          >
            <Icon name="scripts" />
            <span>
              {footActions.loadSlow && footActions.bot
                ? `Waiting for ${machineOf(footActions.bot)}`
                : "Load"}
            </span>
          </button>
          <button
            type="button"
            class="btn pri"
            data-do="picker-start"
            aria-busy={footActions.startSent != null ? "true" : undefined}
            disabled={footActions.startSent == null && session.sending != null}
            onclick={() => {
              if (!session.sending) void picker.go("start");
            }}
          >
            <Icon name="play" />
            <span>
              {footActions.startSlow && footActions.bot
                ? `Waiting for ${machineOf(footActions.bot)}`
                : "Load and start"}
            </span>
          </button>
        </div>
      {/if}
    {/if}
  </footer>
</dialog>
