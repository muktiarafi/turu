<script lang="ts">
  import { clock, exact, plural } from "../lib/format";
  import { monitor } from "../lib/state.svelte";
  import type { JournalKind, StateTone } from "../lib/types";
  import Icon from "./Icon.svelte";
  import StateBadge from "./StateBadge.svelte";
  import Who from "./Who.svelte";

  type FilterKind = "all" | "err" | "conn";

  let dialogEl: HTMLDialogElement | undefined = $state();
  let filter = $state<FilterKind>("all");

  $effect(() => {
    if (!dialogEl) return;
    if (monitor.journalDialogOpen && !dialogEl.open) {
      dialogEl.returnValue = "";
      dialogEl.showModal();
    } else if (!monitor.journalDialogOpen && dialogEl.open) {
      dialogEl.close();
    }
  });

  let linkBadge = $derived<readonly [StateTone, string]>(
    {
      live: ["ok", "Live"] as const,
      connecting: ["warn", "Connecting"] as const,
      lost: ["bad", "Reconnecting"] as const,
      key: ["bad", "Key needed"] as const,
    }[monitor.link] ?? ["off", monitor.link],
  );

  let sinceText = $derived(
    monitor.link === "live" && monitor.since > 0
      ? `Connected ${clock((monitor.nowPerf - monitor.since) / 1000)}`
      : monitor.heard > 0
        ? `Last state ${clock((monitor.nowPerf - monitor.heard) / 1000)} ago`
        : "No state yet",
  );

  let hostText = $derived(
    monitor.state
      ? `Turu ${monitor.state.version} · up ${clock(monitor.state.uptimeSeconds)}`
      : "Host not reached",
  );

  let errCount = $derived(
    monitor.journal.filter((entry) => entry.kind === "err").length,
  );
  let connCount = $derived(
    monitor.journal.filter((entry) => entry.kind === "conn").length,
  );

  let filters = $derived<readonly (readonly [FilterKind, string])[]>([
    ["all", `All (${monitor.journal.length})`],
    ["err", `Errors (${errCount})`],
    ["conn", `Connection (${connCount})`],
  ]);

  let visibleEntries = $derived(
    (filter === "all"
      ? monitor.journal
      : monitor.journal.filter((entry) => entry.kind === filter)
    )
      .slice()
      .reverse()
      .map((entry) => ({ entry, parts: splitQuery(entry.text) })),
  );

  function splitQuery(text: string): {
    readonly head: string;
    readonly query: string;
    readonly tail: string;
  } {
    const q = text.indexOf("?");
    if (q < 0) return { head: text, query: "", tail: "" };
    const space = text.indexOf(" ", q);
    return {
      head: text.slice(0, q),
      query: space < 0 ? text.slice(q) : text.slice(q, space),
      tail: space < 0 ? "" : text.slice(space),
    };
  }

  function entryClass(kind: JournalKind): string | undefined {
    if (kind === "err") return "bad";
    if (kind === "conn") return "conn";
    return undefined;
  }

  function copyReport() {
    const state = monitor.state;
    const header = [
      "Turu Monitor & Control diagnostics",
      `Version: ${state?.version ?? "unknown"}`,
      `Uptime: ${state ? clock(state.uptimeSeconds) : "unknown"}`,
      `Connection: ${monitor.link} (${monitor.reconnects} reconnects, ${monitor.drops} drops)`,
      `Viewport: ${window.innerWidth}x${window.innerHeight}`,
      "---",
    ];
    const lines = monitor.journal.map(
      (entry) =>
        `${new Date(entry.at).toISOString()} [${entry.kind || "cmd"}] ${entry.name ? `${entry.name}: ` : ""}${entry.text}`,
    );
    const report = [...header, ...(lines.length ? lines : ["(no entries)"])].join(
      "\n",
    );
    void monitor.copy(report);
  }

  function handleClose() {
    monitor.journalDialogOpen = false;
  }
</script>

<dialog
  bind:this={dialogEl}
  id="journalDialog"
  class="wide"
  aria-labelledby="journalTitle"
  onclose={handleClose}
>
  <form method="dialog">
    <h2 id="journalTitle">Recent commands</h2>
    <p>
      Live connection status, recent commands, and errors from this session.
      Cleared when you close the page.
    </p>
    <div class="diag-bar" id="journalMeta">
      <StateBadge kind={linkBadge[0]} text={linkBadge[1]} />
      <span>{sinceText}</span>
      <span>{plural(monitor.reconnects, "reconnect")}</span>
      <span>{hostText}</span>
      {#if monitor.lastError}
        <span class="bad">{monitor.lastError}</span>
      {/if}
    </div>
    <div class="diag-tools">
      <div class="seg" id="journalFilter" role="group" aria-label="Filter log">
        {#each filters as [id, label] (id)}
          <button
            type="button"
            data-journal-filter={id}
            aria-pressed={filter === id}
            onclick={() => (filter = id)}
          >
            {label}
          </button>
        {/each}
      </div>
      <button
        class="btn"
        type="button"
        data-do="clear-journal"
        onclick={() => monitor.clearJournal()}
      >
        Clear
      </button>
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="log" id="journal" tabindex="0" aria-label="Recent commands">
      {#if visibleEntries.length > 0}
        {#each visibleEntries as { entry, parts }, idx (`${entry.at}-${idx}`)}
          <p class={entryClass(entry.kind)}>
            <time>{exact(entry.at)}</time>
            {" "}
            {#if entry.name}
              <Who name={entry.name} />{" "}
            {/if}
            {parts.head}{#if parts.query}<span class="priv">{parts.query}</span>{/if}{parts.tail}
          </p>
        {/each}
      {:else}
        <p class="quiet">
          {monitor.journal.length > 0
            ? "No entries match this filter."
            : "No commands sent yet."}
        </p>
      {/if}
    </div>
    <div class="ends">
      <button
        class="btn"
        type="button"
        data-do="copy-journal"
        onclick={copyReport}
      >
        <Icon name="copy" />Copy report
      </button>
      <button class="btn pri" value="close">Close</button>
    </div>
  </form>
</dialog>
