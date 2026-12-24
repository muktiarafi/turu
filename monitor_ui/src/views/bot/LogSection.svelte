<script lang="ts">
  import { tick, untrack } from "svelte";
  import Icon from "../../components/Icon.svelte";
  import { authHeaders, botPath, readEvents } from "../../lib/api";
  import { exact } from "../../lib/format";
  import { EVENT_KIND } from "../../lib/model";
  import { monitor } from "../../lib/state.svelte";
  import type {
    BotDetail,
    BotEntry,
    LogLine,
    LogStreamPayload,
  } from "../../lib/types";

  const LOG_TABS: readonly (readonly ["events" | "script" | "debug", string])[] =
    [
      ["events", "Events"],
      ["script", "Script log"],
      ["debug", "Debug log"],
    ];

  const MAX_LOG_LINES = 2000;

  interface KeyedLogLine extends LogLine {
    readonly seq: number;
  }

  let {
    bot,
    detail,
  }: {
    bot: BotEntry;
    detail: BotDetail | null;
  } = $props();

  let logBoxEl: HTMLDivElement | undefined = $state();
  let streamLines = $state<KeyedLogLine[]>([]);
  let streamConnected = $state(false);
  let nextCursor = 0;
  let lineSeq = 0;

  // Primitive derivations prevent the SSE $effect from restarting on every parent `bot` frame.
  let botId = $derived(bot.id);
  let online = $derived(bot.online);

  let eventList = $derived(
    detail?.events ? [...detail.events].reverse() : (bot.recent ?? []),
  );

  $effect(() => {
    const mode = monitor.botLook.log;
    const id = botId;
    const isOnline = online;
    if (mode === "events" || !isOnline) {
      return;
    }

    streamLines = [];
    streamConnected = false;
    nextCursor = 0;

    let cancelled = false;
    let activeController: AbortController | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;

    const connect = async () => {
      if (cancelled) return;
      const controller = (activeController = new AbortController());
      try {
        const headers = untrack(() => authHeaders());
        const response = await fetch(
          botPath(id, `/log/stream?type=${mode}&since=${nextCursor}`),
          {
            headers,
            cache: "no-store",
            signal: controller.signal,
          },
        );
        if (!response.ok || !response.body) {
          throw new Error(`HTTP ${response.status}`);
        }
        if (cancelled) return;
        streamConnected = true;
        await readEvents(response, "lines", (data) => {
          if (cancelled) return;
          let payload: LogStreamPayload;
          try {
            payload = JSON.parse(data) as LogStreamPayload;
          } catch {
            return;
          }
          const wasAtBottom = logBoxEl
            ? logBoxEl.scrollHeight -
                logBoxEl.scrollTop -
                logBoxEl.clientHeight <
              24
            : true;
          nextCursor = payload.next;
          const incoming = Array.isArray(payload.lines) ? payload.lines : [];
          if (incoming.length > 0) {
            const keyed: KeyedLogLine[] = incoming.map((line) => ({
              seq: ++lineSeq,
              time: line.time,
              text: line.text,
            }));
            const combined = [...streamLines, ...keyed];
            streamLines =
              combined.length > MAX_LOG_LINES
                ? combined.slice(combined.length - MAX_LOG_LINES)
                : combined;
            if (wasAtBottom) {
              void tick().then(() => {
                if (logBoxEl) logBoxEl.scrollTop = logBoxEl.scrollHeight;
              });
            }
          }
        });
      } catch {
        // Stream ended or aborted; reconnect below unless cancelled.
      }
      if (!cancelled) {
        retryTimer = setTimeout(() => void connect(), 2000);
      }
    };

    void connect();

    return () => {
      cancelled = true;
      activeController?.abort();
      if (retryTimer != null) clearTimeout(retryTimer);
    };
  });

  function copyLog() {
    const text = streamLines
      .map((line) => `${exact(line.time)} ${line.text}`)
      .join("\n");
    void monitor.copy(text);
  }
</script>

<div class="title">
  <div class="seg" role="group">
    {#each LOG_TABS as [id, label] (id)}
      <button
        type="button"
        data-log={id}
        aria-pressed={monitor.botLook.log === id}
        onclick={() => (monitor.botLook.log = id)}
      >
        {label}
      </button>
    {/each}
  </div>
  {#if monitor.botLook.log !== "events" && online}
    <button
      type="button"
      class="btn"
      data-do="copy-log"
      aria-label="Copy the log"
      onclick={copyLog}
    >
      <Icon name="copy" /><span>Copy</span>
    </button>
  {/if}
</div>

{#if monitor.botLook.log === "events"}
  {#if eventList.length > 0}
    <ol class="events long">
      {#each eventList as ev (`${ev.seq} ${ev.at}`)}
        <li data-key={`${ev.seq} ${ev.at}`}>
          <time>{exact(ev.at)}</time>
          <i class={`dot ${EVENT_KIND[ev.kind] ?? "off"}`}></i>
          <span>{ev.kind === "drop" ? `Dropped ${ev.text ?? ""}` : (ev.text ?? "")}</span>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="quiet">
      Drops, deaths, relogins, and script activity will appear here.
    </p>
  {/if}
{:else if !online}
  <p class="quiet">Logs are only available while the bot is online.</p>
{:else}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    bind:this={logBoxEl}
    class="log"
    id="log"
    data-live
    data-key={monitor.botLook.log}
    tabindex="0"
    role="log"
    aria-label={monitor.botLook.log === "script" ? "Script log" : "Debug log"}
  >
    {#if streamLines.length > 0}
      {#each streamLines as line (line.seq)}
        <p><time>{exact(line.time)}</time> {line.text}</p>
      {/each}
    {:else if streamConnected}
      <p class="quiet">Nothing logged yet.</p>
    {/if}
  </div>
{/if}
