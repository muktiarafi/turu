<script lang="ts">
  import { tick, untrack } from "svelte";
  import Icon from "../../components/Icon.svelte";
  import { authHeaders, botPath, readEvents } from "../../lib/api";
  import {
    CHAT_CHANNELS,
    CHAT_CHANNEL_LABELS,
    CHAT_CHANNEL_PLACEHOLDERS,
    CHAT_ECHO_MS,
    CHAT_UNSEEN_HINT,
    chatLineKey,
    cleanTypedChat,
    dayKey,
    daySeparatorLabel,
    formatChatError,
    isChatChannel,
    isSlashWhisper,
    mergeChatLines,
    sentSlashFeedback,
    tidyChatLines,
  } from "../../lib/chat";
  import { commands, SLOW_MS } from "../../lib/commands.svelte";
  import { plural, short } from "../../lib/format";
  import { inGame, machineOf, nameOf } from "../../lib/model";
  import { monitor } from "../../lib/state.svelte";
  import type {
    BotEntry,
    ChatChannel,
    ChatLine,
    ChatStreamPayload,
  } from "../../lib/types";

  interface ChatSaid {
    readonly text: string;
    readonly bad: boolean;
    readonly until: number;
  }

  interface PendingEcho {
    readonly region: ChatChannel;
    readonly after: number;
  }

  let { bot }: { bot: BotEntry } = $props();

  let feedEl: HTMLDivElement | undefined = $state();
  let sayToEl: HTMLInputElement | undefined = $state();
  let sayTextEl: HTMLInputElement | undefined = $state();

  let lines = $state<ChatLine[] | null>(null);
  let available = $state<boolean>(true);
  let lost = $state<boolean>(false);
  let unseen = $state<number>(0);

  let channel = $state<ChatChannel>("zone");
  let to = $state<string>("");
  let text = $state<string>("");
  let said = $state<ChatSaid | null>(null);

  let stickToEnd = true;
  let echo: PendingEcho | null = null;
  let echoTimer: ReturnType<typeof setTimeout> | null = null;
  let stateEpoch = 0;

  let botId = $derived(bot.id);
  let online = $derived(bot.online);
  let readOnlyReason = $derived(monitor.readOnlyOf(bot));
  let maySay = $derived(inGame(bot) && !readOnlyReason);
  let sendBusyAt = $derived(commands.sentAt(botId, "/chat/send"));
  let sendBusy = $derived(sendBusyAt != null);
  let sendSlow = $derived(
    sendBusyAt != null && monitor.nowPerf - sendBusyAt > SLOW_MS,
  );
  let activeSaid = $derived(
    said && monitor.nowPerf <= said.until ? said : null,
  );
  let textIsWhisper = $derived(isSlashWhisper(text));
  let todayKey = $derived(dayKey(monitor.state?.now ?? Date.now()));
  let renderedLines = $derived(
    (lines ?? []).map((line, idx, list) => ({
      line,
      key: chatLineKey(line),
      sep: daySeparatorLabel(
        line.at,
        idx > 0 ? list[idx - 1].at : undefined,
        todayKey,
      ),
      dayKey: dayKey(line.at),
    })),
  );

  function clearEcho(): void {
    echo = null;
    if (echoTimer != null) {
      clearTimeout(echoTimer);
      echoTimer = null;
    }
  }

  function tell(message: string, bad = false): void {
    said = message
      ? {
          text: message,
          bad,
          until: performance.now() + (bad ? 15_000 : 8_000),
        }
      : null;
  }

  function isAtEnd(box: HTMLDivElement): boolean {
    return box.scrollHeight - box.scrollTop - box.clientHeight < 24;
  }

  function scrollToEnd(box: HTMLDivElement | undefined): void {
    if (box) box.scrollTop = box.scrollHeight;
  }

  // Keep feed pinned to the bottom when resizing (e.g., phone keyboard or whisper input).
  $effect(() => {
    const box = feedEl;
    if (!box || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (stickToEnd) scrollToEnd(box);
    });
    observer.observe(box);
    return () => observer.disconnect();
  });

  // Reset per-bot state and manage `/chat/stream` SSE lifecycle.
  $effect(() => {
    const id = botId;
    const isOnline = online;
    const epoch = ++stateEpoch;

    untrack(() => {
      lines = null;
      available = true;
      lost = false;
      unseen = 0;
      channel = "zone";
      to = "";
      text = "";
      said = null;
      stickToEnd = true;
      clearEcho();
    });

    if (!isOnline) {
      return;
    }

    let cancelled = false;
    let activeController: AbortController | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;

    const connect = async () => {
      if (cancelled) return;
      const controller = (activeController = new AbortController());
      let first = true;
      try {
        const headers = untrack(() => authHeaders());
        const response = await fetch(botPath(id, "/chat/stream"), {
          headers,
          cache: "no-store",
          signal: controller.signal,
        });
        if (!response.ok || !response.body) {
          throw new Error(`HTTP ${response.status}`);
        }
        await readEvents(response, "chat", (data) => {
          if (cancelled || epoch !== stateEpoch) return;
          let payload: ChatStreamPayload;
          try {
            payload = (JSON.parse(data) ?? {}) as ChatStreamPayload;
          } catch {
            return;
          }
          const incoming = tidyChatLines(payload.lines);
          const merged = mergeChatLines(lines, incoming, first);
          lines = merged.lines;
          available = payload.available !== false;
          lost = false;
          if (!first && feedEl && !stickToEnd && merged.added > 0) {
            unseen += merged.added;
          }
          first = false;
          if (
            echo &&
            merged.lines.some(
              (l) =>
                l.mine &&
                l.region === echo!.region &&
                l.seq > echo!.after,
            )
          ) {
            clearEcho();
          }
          if (stickToEnd) {
            unseen = 0;
            void tick().then(() => {
              if (!cancelled && epoch === stateEpoch && stickToEnd) {
                scrollToEnd(feedEl);
              }
            });
          }
        });
      } catch {
        // Stream ended or aborted; reconnect below unless cancelled.
      }
      if (!cancelled && epoch === stateEpoch) {
        lost = true;
        retryTimer = setTimeout(() => void connect(), 2000);
      }
    };

    void connect();

    return () => {
      cancelled = true;
      stateEpoch += 1;
      activeController?.abort();
      if (retryTimer != null) clearTimeout(retryTimer);
      clearEcho();
    };
  });

  function handleFeedScroll() {
    if (!feedEl) return;
    stickToEnd = isAtEnd(feedEl);
    if (stickToEnd && unseen > 0) {
      unseen = 0;
    }
  }

  function jumpToLatest() {
    unseen = 0;
    stickToEnd = true;
    if (feedEl) {
      scrollToEnd(feedEl);
      feedEl.focus({ preventScroll: true });
    }
  }

  function selectChannel(next: ChatChannel) {
    channel = next;
    if (next === "whisper" && !to) {
      void tick().then(() => sayToEl?.focus());
    }
  }

  function whisperTo(sender: string) {
    channel = "whisper";
    to = sender;
    void tick().then(() => sayTextEl?.focus());
  }

  async function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    const currentBot = bot;
    const epoch = stateEpoch;
    if (sendBusy || !maySay) return;

    const line = cleanTypedChat(text);
    const whom = to.trim();
    const slash = line.startsWith("/");
    if (!slash && channel === "whisper" && !whom) {
      tell("Enter a player name to whisper.", true);
      sayToEl?.focus();
      return;
    }
    if (!line) {
      sayTextEl?.focus();
      return;
    }

    const submittedText = text;
    const submittedChannel = channel;
    tell("");
    // Keep focus on the text box so the next line is ready and phone keyboards stay open.
    sayTextEl?.focus();
    const after = lines?.at(-1)?.seq ?? -1;

    try {
      const payload = slash
        ? { text: line }
        : {
            channel: submittedChannel,
            text: line,
            ...(submittedChannel === "whisper" ? { to: whom } : {}),
          };
      const reply = await commands.send(
        currentBot.id,
        "/chat/send",
        payload,
        true,
      );
      if (!reply) return;
      if (epoch !== stateEpoch) return;
      // Preserve anything typed while the request was in flight.
      if (text === submittedText) {
        text = "";
      }
      const region: ChatChannel = isChatChannel(reply.channel)
        ? reply.channel
        : submittedChannel;
      const alreadyEchoed =
        lines?.some(
          (l) => l.mine && l.region === region && l.seq > after,
        ) ?? false;
      clearEcho();
      if (!alreadyEchoed) {
        echo = { region, after };
        echoTimer = setTimeout(() => {
          if (epoch === stateEpoch && echo) {
            const hint = CHAT_UNSEEN_HINT[echo.region];
            clearEcho();
            tell(hint);
          }
        }, CHAT_ECHO_MS);
      }
      if (slash) {
        tell(sentSlashFeedback(region));
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      const why = formatChatError(message);
      if (epoch === stateEpoch && maySay) {
        tell(why, true);
      } else {
        monitor.toast(`Message wasn't sent. ${why}`, {
          name: nameOf(currentBot),
          bad: true,
        });
      }
    }
  }
</script>

{#if !online}
  <p class="quiet">Chat is only available while the bot is online.</p>
{:else if !available}
  <p class="quiet">This bot's host doesn't support reading or sending chat.</p>
{:else}
  {#if lost}
    <p class="quiet" role="status" data-key="lost">
      Chat stream disconnected. Reconnecting…
    </p>
  {/if}

  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    bind:this={feedEl}
    class="feed"
    id="feed"
    data-live
    data-key="feed"
    tabindex="0"
    role="log"
    aria-label="Chat"
    onscroll={handleFeedScroll}
  >
    {#if lines == null}
      <div class="waiting" role="status" aria-label="Loading chat">
        <i></i><i></i><i></i>
      </div>
    {:else if lines.length === 0}
      <p class="quiet">No chat messages since this bot started.</p>
    {:else}
      <ol>
        {#each renderedLines as item (item.key)}
          {#if item.sep}
            <li class="day" data-key={`day ${item.dayKey}`}>{item.sep}</li>
          {/if}
          <li
            data-key={item.key}
            class={`${item.line.region}${item.line.mine ? " mine" : ""}`}
          >
            <time>{short(item.line.at)}</time>
            <em>{CHAT_CHANNEL_LABELS[item.line.region]}</em>
            <p>
              {#if item.line.mine}
                <b>
                  You{#if item.line.to}{" to "}<span class="priv">{item.line.to}</span>{/if}
                </b>
              {:else if maySay}
                <button
                  type="button"
                  class="from"
                  data-act={`to ${item.line.sender}`}
                  title="Whisper to this player"
                  onclick={() => whisperTo(item.line.sender)}
                >
                  <span class="priv">{item.line.sender}</span>
                  <span class="sr">, whisper to them</span>
                </button>
              {:else}
                <b><span class="priv">{item.line.sender}</span></b>
              {/if}
              {" "}<span>{item.line.text}</span>
            </p>
          </li>
        {/each}
      </ol>
    {/if}
  </div>

  {#if unseen > 0}
    <button
      type="button"
      class="btn latest"
      data-key="latest"
      data-act="latest"
      onclick={jumpToLatest}
    >
      <Icon name="down" /><span>{plural(unseen, "new line")}</span>
    </button>
  {/if}

  {#if readOnlyReason}
    <p class="aside" data-key="why">{readOnlyReason}</p>
  {:else if maySay}
    <form id="say" data-key="say" onsubmit={(e) => void handleSubmit(e)}>
      <div class="seg" role="group" aria-label="Where to say it">
        {#each CHAT_CHANNELS as [id, label] (id)}
          <button
            type="button"
            data-key={id}
            data-act={`channel ${id}`}
            aria-pressed={id === channel}
            onclick={() => selectChannel(id)}
          >
            {label}
          </button>
        {/each}
      </div>

      {#if channel === "whisper"}
        <label class="to" data-key="to">
          <span class="sr">Whisper to</span>
          <input
            bind:this={sayToEl}
            type="text"
            id="sayTo"
            class="priv"
            data-say="to"
            bind:value={to}
            placeholder="Player"
            maxlength="40"
            autocomplete="off"
            autocapitalize="none"
            spellcheck="false"
          />
        </label>
      {/if}

      <label class="text" data-key="text">
        <span class="sr">{CHAT_CHANNEL_PLACEHOLDERS[channel]}</span>
        <input
          bind:this={sayTextEl}
          type="text"
          id="sayText"
          class={textIsWhisper ? "priv" : undefined}
          data-say="text"
          bind:value={text}
          placeholder={CHAT_CHANNEL_PLACEHOLDERS[channel]}
          autocomplete="off"
          enterkeyhint="send"
        />
      </label>

      <button
        class="btn pri"
        data-key="send"
        aria-busy={sendBusy || undefined}
      >
        <Icon name="send" /><span>Send</span>
      </button>
    </form>

    <p
      class={`said${activeSaid?.bad ? " bad" : ""}`}
      role="status"
      data-key="said"
    >
      {#if activeSaid}
        {activeSaid.text}
      {:else if sendSlow}
        Waiting for {machineOf(bot)}
      {/if}
    </p>
  {:else}
    <p class="aside" data-key="why">Log in to send chat messages.</p>
  {/if}
{/if}
