<script lang="ts">
  import { untrack } from "svelte";
  import Icon from "../../components/Icon.svelte";
  import StateBadge from "../../components/StateBadge.svelte";
  import { botPath, getJson, postBot } from "../../lib/api";
  import { clock, plural } from "../../lib/format";
  import { can, nameOf } from "../../lib/model";
  import { picker } from "../../lib/picker.svelte";
  import { schedulerStatusTone, tidySchedulerReply } from "../../lib/scheduler";
  import { monitor } from "../../lib/state.svelte";
  import type { BotEntry, SchedulerReply } from "../../lib/types";

  const POLL_MS = 2500;

  let { bot }: { bot: BotEntry } = $props();

  let loadedFor = $state<string | null>(null);
  let data = $state<SchedulerReply | null>(null);
  let failed = $state<string>("");
  let sending = $state<string>("");
  let said = $state<{
    readonly text: string;
    readonly bad: boolean;
    readonly until: number;
  } | null>(null);

  let reqSeq = 0;
  let effectGen = 0;
  let activeController: AbortController | null = null;
  let readingFor: string | null = null;
  let readingSeq = 0;
  let currentBotId: string | null = null;

  let botId = $derived(bot.id);
  let online = $derived(bot.online);
  let canScheduler = $derived(can(bot, "scheduler", monitor.hostCapabilities));
  let whyReadOnly = $derived(monitor.readOnlyOf(bot));
  let allow = $derived(!whyReadOnly);

  let shouldPoll = $derived(
    online &&
      canScheduler &&
      !sending &&
      !failed &&
      Boolean(data?.running || bot.snapshot?.script.scheduler),
  );

  let activeSaid = $derived(
    said && monitor.nowPerf <= said.until ? said : null,
  );

  let running = $derived(Boolean(data?.running));
  let entryRows = $derived.by(() => {
    const entries = data?.entries ?? [];
    return entries.map((entry, idx) => ({
      entry,
      idx,
      kind: schedulerStatusTone(entry.status),
      isCurrent: running && data?.current === idx,
      dur: entry.seconds != null ? clock(entry.seconds) : "–",
    }));
  });

  function showSaid(text: string, bad = false) {
    said = {
      text,
      bad,
      until: performance.now() + (bad ? 15_000 : 6_000),
    };
  }

  function abortRead() {
    if (activeController) {
      activeController.abort();
      activeController = null;
    }
    readingFor = null;
    readingSeq = 0;
  }

  function readPlaylist(id: string, force = false) {
    if (!force && readingFor === id && readingSeq === reqSeq) return;
    abortRead();
    const mine = ++reqSeq;
    const controller = new AbortController();
    activeController = controller;
    readingFor = id;
    readingSeq = mine;
    failed = "";

    void getJson<unknown>(
      botPath(id, "/scheduler"),
      controller.signal,
    ).then(
      (reply) => {
        if (mine === reqSeq && currentBotId === id) {
          loadedFor = id;
          data = tidySchedulerReply(reply);
          failed = "";
        }
      },
      (err) => {
        if (controller.signal.aborted) return;
        if (mine === reqSeq && currentBotId === id) {
          loadedFor = id;
          failed = err instanceof Error ? err.message : String(err);
        }
      },
    ).finally(() => {
      if (readingSeq === mine) {
        readingFor = null;
        readingSeq = 0;
        if (activeController === controller) {
          activeController = null;
        }
      }
    });
  }

  // Initial load & reset on bot switch / offline / unmount ---------------------------------------
  $effect(() => {
    const id = botId;
    const isOnline = online;
    const supported = canScheduler;
    const gen = ++effectGen;
    currentBotId = id;

    untrack(() => {
      reqSeq += 1;
      abortRead();
      loadedFor = null;
      data = null;
      failed = "";
      said = null;
      sending = "";
      if (isOnline && supported) {
        readPlaylist(id, true);
      }
    });

    return () => {
      if (effectGen === gen) {
        effectGen += 1;
      }
      reqSeq += 1;
      abortRead();
      if (currentBotId === id) {
        currentBotId = null;
      }
    };
  });

  // Poll while playlist is running ---------------------------------------------------------------
  $effect(() => {
    const id = botId;
    if (!shouldPoll) return;
    const timer = setInterval(() => {
      if (currentBotId === id && !sending && !failed) {
        readPlaylist(id, false);
      }
    }, POLL_MS);
    return () => clearInterval(timer);
  });

  async function runAction(key: string, route: string) {
    if (sending) return;
    const id = bot.id;
    const botLabel = nameOf(bot);
    const gen = effectGen;

    if (key === "clear") {
      const n = data?.entries?.length ?? 0;
      const ok = await monitor.ask(
        "Clear playlist?",
        [
          { text: `Remove all ${plural(n, "script")} from ` },
          { text: botLabel, priv: true },
          { text: "'s playlist?" },
        ],
        "Clear playlist",
        true,
      );
      if (!ok) return;
    } else if (key === "stop") {
      const ok = await monitor.ask(
        "Stop playlist?",
        [
          { text: "Stop the running playlist and script on " },
          { text: botLabel, priv: true },
          { text: "?" },
        ],
        "Stop playlist",
        true,
      );
      if (!ok) return;
    }

    if (gen !== effectGen || currentBotId !== id || sending) return;

    reqSeq += 1;
    abortRead();
    sending = key;
    said = null;
    try {
      const reply = await postBot(id, route);
      if (gen === effectGen && currentBotId === id) {
        reqSeq += 1;
        loadedFor = id;
        data = tidySchedulerReply(reply);
        failed = "";
      }
      monitor.note(`POST ${route} done`, botLabel, "cmd");
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`POST ${route} failed: ${message}`, botLabel, "err");
      if (gen === effectGen && currentBotId === id) {
        showSaid(message, true);
      }
    } finally {
      if (gen === effectGen && currentBotId === id) {
        sending = "";
      }
    }
  }

  function openAddScript() {
    const id = bot.id;
    const botLabel = nameOf(bot);
    const gen = effectGen;
    picker.openCustom({
      section: "scripts",
      forFragments: [
        { text: "to add to " },
        { text: botLabel, priv: true },
        { text: "'s playlist" },
      ],
      actionLabel: "Add to playlist",
      botId: id,
      onPick: async (script) => {
        if (gen === effectGen && currentBotId === id) {
          reqSeq += 1;
          abortRead();
        }
        const reply = await postBot(
          id,
          `/scheduler/add?path=${encodeURIComponent(script.path)}&download=1`,
        );
        monitor.note(`Added ${script.path} to playlist`, botLabel, "cmd");
        if (gen === effectGen && currentBotId === id) {
          reqSeq += 1;
          loadedFor = id;
          data = tidySchedulerReply(reply);
          failed = "";
          showSaid(
            `Added ${script.name || (script.path.split("/").pop() ?? script.path)}.`,
          );
        }
      },
    });
  }
</script>

{#if !online}
  <p class="quiet">Playlist is only available while the bot is online.</p>
{:else if !canScheduler}
  <p class="quiet">
    This bot is running an older version of Turu that doesn't support remote
    playlists.
  </p>
{:else if loadedFor !== bot.id || !data}
  {#if loadedFor === bot.id && failed}
    <p class="bad" role="alert">Couldn't load playlist: {failed}</p>
    <button
      type="button"
      class="btn"
      data-sched="again"
      onclick={() => readPlaylist(bot.id, true)}
    >
      Try again
    </button>
  {:else}
    <div class="waiting" role="status" aria-label="Loading playlist">
      <p><i></i><i></i></p>
      <p><i></i><i></i></p>
      <p><i></i><i></i></p>
    </div>
  {/if}
{:else}
  <p class="quiet">{data.summary || plural(entryRows.length, "script")}</p>

  {#if allow}
    <div class="acts">
      {#if running}
        <button
          type="button"
          class="btn dan"
          data-sched-cmd="stop"
          data-sched-route="/scheduler/stop"
          aria-busy={sending === "stop" ? "true" : undefined}
          onclick={() => {
            if (!sending) void runAction("stop", "/scheduler/stop");
          }}
        >
          <Icon name="stop" /><span>Stop playlist</span>
        </button>
      {:else}
        <button
          type="button"
          class={`btn${entryRows.length > 0 ? " pri" : ""}`}
          data-sched-cmd="start"
          data-sched-route="/scheduler/start"
          disabled={entryRows.length === 0 || Boolean(sending)}
          aria-busy={sending === "start" ? "true" : undefined}
          onclick={() => {
            if (!sending) void runAction("start", "/scheduler/start");
          }}
        >
          <Icon name="play" /><span>Start playlist</span>
        </button>
        <button
          type="button"
          class={`btn${entryRows.length === 0 ? " pri" : ""}`}
          data-sched="add"
          disabled={Boolean(sending)}
          onclick={openAddScript}
        >
          <Icon name="plus" /><span>Add script</span>
        </button>
        {#if entryRows.length > 0}
          <button
            type="button"
            class="btn dan"
            data-sched-cmd="clear"
            data-sched-route="/scheduler/clear"
            aria-busy={sending === "clear" ? "true" : undefined}
            onclick={() => {
              if (!sending) void runAction("clear", "/scheduler/clear");
            }}
          >
            <Icon name="trash" /><span>Clear</span>
          </button>
        {/if}
      {/if}
    </div>
  {:else if whyReadOnly}
    <p class="aside">{whyReadOnly}</p>
  {/if}

  {#if activeSaid}
    <p class={`said${activeSaid.bad ? " bad" : ""}`} role="status">
      {activeSaid.text}
    </p>
  {/if}

  {#if entryRows.length > 0}
    <ol class="sched-list">
      {#each entryRows as row (row.entry.id)}
        <li
          class={row.isCurrent ? "sched-row current" : "sched-row"}
          data-key={row.entry.id}
        >
          <span class="sched-num">{row.idx + 1}</span>
          <div class="sched-name">
            <b title={row.entry.path}>{row.entry.name}</b>
            <small>{row.dur}</small>
          </div>
          <div class="sched-state">
            <StateBadge kind={row.kind} text={row.entry.status} />
          </div>
          {#if allow && !running}
            <div class="acts">
              <button
                type="button"
                class="btn sq quietly"
                data-sched-cmd={`up:${row.entry.id}`}
                data-sched-route={`/scheduler/move?id=${encodeURIComponent(row.entry.id)}&by=-1`}
                aria-label={`Move ${row.entry.name} up`}
                disabled={row.idx === 0 || Boolean(sending)}
                onclick={() =>
                  void runAction(
                    `up:${row.entry.id}`,
                    `/scheduler/move?id=${encodeURIComponent(row.entry.id)}&by=-1`,
                  )}
              >
                <Icon name="up" />
              </button>
              <button
                type="button"
                class="btn sq quietly"
                data-sched-cmd={`dn:${row.entry.id}`}
                data-sched-route={`/scheduler/move?id=${encodeURIComponent(row.entry.id)}&by=1`}
                aria-label={`Move ${row.entry.name} down`}
                disabled={row.idx === entryRows.length - 1 || Boolean(sending)}
                onclick={() =>
                  void runAction(
                    `dn:${row.entry.id}`,
                    `/scheduler/move?id=${encodeURIComponent(row.entry.id)}&by=1`,
                  )}
              >
                <Icon name="down" />
              </button>
              <button
                type="button"
                class="btn sq quietly"
                data-sched-cmd={`rm:${row.entry.id}`}
                data-sched-route={`/scheduler/remove?id=${encodeURIComponent(row.entry.id)}`}
                aria-label={`Remove ${row.entry.name}`}
                disabled={Boolean(sending)}
                onclick={() =>
                  void runAction(
                    `rm:${row.entry.id}`,
                    `/scheduler/remove?id=${encodeURIComponent(row.entry.id)}`,
                  )}
              >
                <Icon name="trash" />
              </button>
            </div>
          {/if}
        </li>
      {/each}
    </ol>
  {:else}
    <p class="quiet">
      The playlist is empty. Add scripts from Search Scripts to run them one
      after another.
    </p>
  {/if}
{/if}
