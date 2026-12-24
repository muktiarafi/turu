<script lang="ts">
  import { tick, untrack } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import CommandButton from "../../components/CommandButton.svelte";
  import Icon from "../../components/Icon.svelte";
  import { botPath, getJson } from "../../lib/api";
  import { commands, SLOW_MS } from "../../lib/commands.svelte";
  import { isRecord } from "../../lib/control";
  import { fmt, plural, span } from "../../lib/format";
  import {
    inGame,
    LOGIN,
    machineOf,
    nameOf,
    scriptRuns,
  } from "../../lib/model";
  import { monitor } from "../../lib/state.svelte";
  import type {
    BankReadData,
    BotEntry,
    CommandReply,
    DropsReadData,
    LoadoutEntry,
    LoadoutsReadData,
    QuestEntry,
    QuestLookupResult,
    QuestsReadData,
    VaultItem,
    VaultItemKind,
    VaultSortOrder,
    VaultTab,
  } from "../../lib/types";
  import {
    bankAge,
    byItemName,
    capSentence,
    filterAndSortItems,
    formatDepositAcMiscReport,
    formatDropReport,
    formatEquipReport,
    formatMoveReport,
    formatNamesList,
    formatSinglePickupReport,
    itemAbout,
    itemAmount,
    LOADOUT_SOURCES,
    missingLoadoutItems,
    PLACE_TO_TAB,
    READ_GAP_MS,
    readBotLoadouts,
    tidyBagReply,
    tidyBankCached,
    tidyBankLoaded,
    tidyDrops,
    tidyQuestLookup,
    tidyQuests,
    VAULT_KINDS,
    VAULT_ORDERS,
    VAULT_READ_NAMES,
    VAULT_TAB_NEEDS,
    vaultChangesForRoute,
    vaultReadKey,
    type VaultActionReport,
    type VaultListFilter,
    type VaultReadName,
  } from "../../lib/vault";

  interface ReadSlot<T> {
    key: string | null;
    asking: string | null;
    turn: number;
    at: number;
    value: T | null;
    problem: string;
  }

  interface InlineQuestion {
    readonly place: string;
    readonly title: string;
    readonly text: string;
    readonly ok: string;
    readonly go: () => void;
  }

  interface VaultSaid {
    readonly text: string;
    readonly bad: boolean;
    readonly until: number;
  }

  const VAULT_TABS: readonly (readonly [VaultTab, string])[] = [
    ["bag", "Bag"],
    ["bank", "Bank"],
    ["drops", "Drops"],
    ["quests", "Quests"],
  ];

  function unread<T>(): ReadSlot<T> {
    return {
      key: null,
      asking: null,
      turn: 0,
      at: -Infinity,
      value: null,
      problem: "",
    };
  }

  let { bot }: { bot: BotEntry } = $props();

  // Read slots -----------------------------------------------------------------------------------
  let bagRead = $state<ReadSlot<readonly VaultItem[]>>(unread());
  let bankRead = $state<ReadSlot<BankReadData>>(unread());
  let setsRead = $state<ReadSlot<LoadoutsReadData>>(unread());
  let dropsRead = $state<ReadSlot<DropsReadData>>(unread());
  let questsRead = $state<ReadSlot<QuestsReadData>>(unread());
  let readTick = $state(0);

  // Per-bot UI state -----------------------------------------------------------------------------
  let bagFilter = $state<VaultListFilter>({ q: "", kind: "all", order: "name" });
  let bankFilter = $state<VaultListFilter>({ q: "", kind: "all", order: "name" });
  let question = $state<InlineQuestion | null>(null);
  let said = new SvelteMap<string, VaultSaid>();
  let lookup = $state<{
    id: string;
    asking: boolean;
    found: QuestLookupResult | null;
    problem: string;
  }>({ id: "", asking: false, found: null, problem: "" });
  let choosingQuestId = $state<number | null>(null);
  let chosenRewardId = $state<number>(0);

  let questInputEl: HTMLInputElement | undefined = $state();

  // Imperative lifecycle guards ------------------------------------------------------------------
  let sessionId = 0;
  let activeBotId: string | null = null;
  let wasDrawn = false;
  let lastTab: VaultTab | null = null;
  let mounted = true;

  let controllers: Record<VaultReadName, AbortController | null> = {
    bag: null,
    bank: null,
    sets: null,
    drops: null,
    quests: null,
  };
  let gapTimers: Record<VaultReadName, ReturnType<typeof setTimeout> | null> = {
    bag: null,
    bank: null,
    sets: null,
    drops: null,
    quests: null,
  };
  let lookupController: AbortController | null = null;

  function abortRead(name: VaultReadName) {
    const c = controllers[name];
    if (c) {
      c.abort();
      controllers[name] = null;
    }
    const t = gapTimers[name];
    if (t != null) {
      clearTimeout(t);
      gapTimers[name] = null;
    }
  }

  function abortAllReads() {
    for (const name of VAULT_READ_NAMES) abortRead(name);
    if (lookupController) {
      lookupController.abort();
      lookupController = null;
    }
  }

  function getSlot(name: VaultReadName): ReadSlot<unknown> {
    switch (name) {
      case "bag":
        return bagRead;
      case "bank":
        return bankRead;
      case "sets":
        return setsRead;
      case "drops":
        return dropsRead;
      case "quests":
        return questsRead;
    }
  }

  function setSlot(name: VaultReadName, next: ReadSlot<unknown>) {
    switch (name) {
      case "bag":
        bagRead = next as ReadSlot<readonly VaultItem[]>;
        break;
      case "bank":
        bankRead = next as ReadSlot<BankReadData>;
        break;
      case "sets":
        setsRead = next as ReadSlot<LoadoutsReadData>;
        break;
      case "drops":
        dropsRead = next as ReadSlot<DropsReadData>;
        break;
      case "quests":
        questsRead = next as ReadSlot<QuestsReadData>;
        break;
    }
  }

  function invalidateReads(names: readonly VaultReadName[] = VAULT_READ_NAMES) {
    for (const name of names) {
      abortRead(name);
      const s = getSlot(name);
      setSlot(name, {
        ...s,
        key: null,
        asking: null,
        turn: s.turn + 1,
      });
    }
    readTick += 1;
  }

  function clearAsking(name: VaultReadName) {
    abortRead(name);
    const s = getSlot(name);
    if (s.asking != null) {
      setSlot(name, { ...s, asking: null });
    }
  }

  function clearAllAsking() {
    for (const name of VAULT_READ_NAMES) clearAsking(name);
    if (lookupController) {
      lookupController.abort();
      lookupController = null;
    }
  }
  function resetBotState() {
    abortAllReads();
    bagRead = unread();
    bankRead = unread();
    setsRead = unread();
    dropsRead = unread();
    questsRead = unread();
    bagFilter = { q: "", kind: "all", order: "name" };
    bankFilter = { q: "", kind: "all", order: "name" };
    question = null;
    said.clear();
    lookup = { id: "", asking: false, found: null, problem: "" };
    choosingQuestId = null;
    chosenRewardId = 0;
  }

  // Derived bot/tab state ------------------------------------------------------------------------
  let botId = $derived(bot.id);
  let snap = $derived(bot.snapshot);
  let isDrawn = $derived(inGame(bot));
  let whyReadOnly = $derived(monitor.readOnlyOf(bot));
  let mayAct = $derived(!whyReadOnly);
  let activeTab = $derived<VaultTab>(monitor.botLook.vaultTab);

  let canAnswer = $derived(
    bot.online &&
      snap != null &&
      (snap.state === "playing" || snap.state === "dead") &&
      !snap.relogging,
  );

  // Per-slot reactive invalidation keys (only change when relevant snapshot fields change) -------
  let bagKey = $derived(
    canAnswer && snap && activeTab === "bag"
      ? vaultReadKey("bag", snap)
      : null,
  );
  let setsKey = $derived(
    canAnswer && snap && activeTab === "bag"
      ? vaultReadKey("sets", snap)
      : null,
  );
  let bankKey = $derived(
    canAnswer && snap && (activeTab === "bank" || bankRead.at < 0)
      ? vaultReadKey("bank", snap)
      : null,
  );
  let dropsKey = $derived(
    canAnswer && snap && activeTab === "drops"
      ? vaultReadKey("drops", snap)
      : null,
  );
  let questsKey = $derived(
    canAnswer && snap && (activeTab === "quests" || questsRead.at < 0)
      ? vaultReadKey("quests", snap)
      : null,
  );

  // Bot switch, drawn transition, and tab switch lifecycle ---------------------------------------
  $effect(() => {
    const id = botId;
    const drawn = isDrawn;
    const tab = activeTab;
    untrack(() => {
      mounted = true;
      const switched = activeBotId !== id;
      const reopened = drawn && !wasDrawn;
      const tabChanged = lastTab !== null && lastTab !== tab;
      wasDrawn = drawn;
      lastTab = tab;

      if (!drawn) {
        question = null;
        if (switched) {
          sessionId += 1;
          activeBotId = id;
          resetBotState();
        } else {
          clearAllAsking();
        }
        return;
      }

      if (switched) {
        sessionId += 1;
        activeBotId = id;
        resetBotState();
        readTick += 1;
      } else if (reopened) {
        invalidateReads();
      } else if (tabChanged) {
        question = null;
        invalidateReads(VAULT_TAB_NEEDS[tab]);
      }
    });
  });

  // Cleanup on unmount ---------------------------------------------------------------------------
  $effect(() => {
    return () => {
      mounted = false;
      sessionId += 1;
      abortAllReads();
    };
  });

  // Fetchers -------------------------------------------------------------------------------------
  async function fetchSlot(
    name: VaultReadName,
    id: string,
    signal: AbortSignal,
  ): Promise<unknown> {
    switch (name) {
      case "bag":
        return tidyBagReply(
          await getJson<unknown>(
            botPath(id, "/inventory?container=inventory&full=1"),
            signal,
          ),
        );
      case "bank": {
        const inv = await getJson<unknown>(
          botPath(id, "/inventory?container=bank&full=1"),
          signal,
        );
        const bankObj =
          isRecord(inv) && isRecord(inv.bank) ? inv.bank : null;
        if (bankObj?.loaded === true) {
          return tidyBankLoaded(bankObj);
        }
        const gear = await getJson<unknown>(botPath(id, "/gear"), signal);
        return tidyBankCached(gear);
      }
      case "sets":
        return readBotLoadouts(id, signal);
      case "drops": {
        const [dropsRaw, tempRaw] = await Promise.all([
          getJson<unknown>(botPath(id, "/drops"), signal),
          getJson<unknown>(botPath(id, "/inventory?container=temp"), signal),
        ]);
        return tidyDrops(dropsRaw, tempRaw);
      }
      case "quests":
        return tidyQuests(
          await getJson<unknown>(botPath(id, "/quests"), signal),
        );
    }
  }

  function currentKeyFor(name: VaultReadName): string | null {
    switch (name) {
      case "bag":
        return bagKey;
      case "sets":
        return setsKey;
      case "bank":
        return bankKey;
      case "drops":
        return dropsKey;
      case "quests":
        return questsKey;
    }
  }

  function scheduleRead(name: VaultReadName, id: string, key: string) {
    const slot = getSlot(name);
    if (slot.key === key || slot.asking != null) return;
    const elapsed = performance.now() - slot.at;
    const waitMs = slot.key == null ? 0 : READ_GAP_MS - elapsed;
    if (waitMs > 0) {
      if (gapTimers[name] == null) {
        gapTimers[name] = setTimeout(() => {
          gapTimers[name] = null;
          if (mounted && activeBotId === id) {
            readTick += 1;
          }
        }, waitMs + 20);
      }
      return;
    }

    abortRead(name);
    const mine = sessionId;
    const turn = slot.turn + 1;
    const controller = new AbortController();
    controllers[name] = controller;
    setSlot(name, { ...slot, asking: key, turn });

    void fetchSlot(name, id, controller.signal)
      .then((value) => ({ value, problem: "" }))
      .catch((err) => ({
        value: null as unknown,
        problem: err instanceof Error ? err.message : String(err),
      }))
      .then(({ value, problem }) => {
        if (controllers[name] === controller) controllers[name] = null;
        if (controller.signal.aborted || !mounted || mine !== sessionId) return;
        const current = getSlot(name);
        if (turn !== current.turn) return;
        setSlot(name, {
          ...current,
          key,
          asking: null,
          at: performance.now(),
          problem,
          value: value ?? current.value,
        });
        const latestKey = currentKeyFor(name);
        if (latestKey != null && latestKey !== key) {
          scheduleRead(name, id, latestKey);
        }
      });
  }

  $effect(() => {
    const id = botId;
    const key = bagKey;
    void readTick;
    untrack(() => {
      if (key != null) scheduleRead("bag", id, key);
      else clearAsking("bag");
    });
  });

  $effect(() => {
    const id = botId;
    const key = setsKey;
    void readTick;
    untrack(() => {
      if (key != null) scheduleRead("sets", id, key);
      else clearAsking("sets");
    });
  });

  $effect(() => {
    const id = botId;
    const key = bankKey;
    void readTick;
    untrack(() => {
      if (key != null) scheduleRead("bank", id, key);
      else clearAsking("bank");
    });
  });

  $effect(() => {
    const id = botId;
    const key = dropsKey;
    void readTick;
    untrack(() => {
      if (key != null) scheduleRead("drops", id, key);
      else clearAsking("drops");
    });
  });

  $effect(() => {
    const id = botId;
    const key = questsKey;
    void readTick;
    untrack(() => {
      if (key != null) scheduleRead("quests", id, key);
      else clearAsking("quests");
    });
  });

  // Inline feedback & question helpers -----------------------------------------------------------
  function tell(place: string, text: string, bad = false) {
    if (text) {
      said.set(place, {
        text,
        bad,
        until: performance.now() + (bad ? 15_000 : 8_000),
      });
    } else {
      said.delete(place);
    }
  }

  function liveSaid(place: string): VaultSaid | null {
    const entry = said.get(place);
    if (!entry) return null;
    if (monitor.nowPerf > entry.until) return null;
    return entry;
  }

  function isSlow(names: readonly string[]): boolean {
    for (const name of names) {
      const at = commands.sentAt(bot.id, "", name);
      if (at != null && monitor.nowPerf - at > SLOW_MS) return true;
    }
    return false;
  }

  function focusRow(place: string) {
    void tick().then(() => {
      const match = [
        ...document.querySelectorAll<HTMLElement>(".section.vault [data-key]"),
      ].find((el) => el.dataset.key === place);
      const target = match?.matches(".btn")
        ? match
        : match?.querySelector<HTMLElement>("button");
      target?.focus({ preventScroll: true });
    });
  }

  function openQuestion(
    b: BotEntry,
    place: string,
    spec: { readonly title: string; readonly ok: string; readonly go: () => void },
  ) {
    const script = (monitor.byId(b.id) ?? b).snapshot?.script.name;
    said.delete(place);
    question = {
      place,
      title: spec.title,
      text: `${script ? `${script} is` : "A script is"} running and will stay stopped afterward.`,
      ok: `Stop and ${spec.ok.split(" ")[0]}`,
      go: spec.go,
    };
    void tick().then(() => {
      document
        .querySelector<HTMLButtonElement>(".stops [data-act=no]")
        ?.focus();
    });
  }

  function cancelQuestion() {
    if (!question) return;
    const { place } = question;
    question = null;
    focusRow(place);
  }

  function confirmQuestion() {
    if (!question) return;
    const { place, go } = question;
    go();
    focusRow(place);
  }

  async function press(
    b: BotEntry,
    place: string,
    route: string,
    as: string,
    done: (reply: CommandReply) => VaultActionReport,
    stops: {
      readonly title: string;
      readonly ok: string;
      readonly go: () => void;
    } | null = null,
  ): Promise<CommandReply | null> {
    if (commands.sentAt(b.id, "", as) != null) return null;
    const mine = sessionId;
    const changes = vaultChangesForRoute(route);
    const markStale = () => {
      if (mounted && (mine === sessionId || activeBotId === b.id)) {
        invalidateReads(changes);
      }
    };
    const isSeen = () =>
      mounted &&
      mine === sessionId &&
      wasDrawn &&
      PLACE_TO_TAB[place.split(" ")[0]] === monitor.botLook.vaultTab;

    question = null;
    tell(place, "");
    try {
      const reply = await commands.send(b.id, route, undefined, true, as);
      if (!reply) return null;
      markStale();
      const { text, here = false, bad = false, of = "" } = done(reply);
      if (text && here && isSeen()) {
        tell(place, text, bad);
      } else if (text) {
        monitor.toast(`${of ? `${of}: ` : ""}${text}`, {
          name: nameOf(b),
          bad,
        });
      }
      return reply;
    } catch (err) {
      markStale();
      const message = err instanceof Error ? err.message : String(err);
      if (stops && isSeen() && /script is running/i.test(message)) {
        openQuestion(b, place, stops);
      } else if (isSeen()) {
        tell(place, capSentence(message), true);
      } else {
        monitor.toast(capSentence(message), { name: nameOf(b), bad: true });
      }
      return null;
    }
  }

  function gearAction(
    place: string,
    route: string,
    as: string,
    verb: string,
    done: (reply: CommandReply) => VaultActionReport,
  ) {
    const b = bot;
    const stops = {
      title: `Stop the script and ${verb}?`,
      ok: verb,
      go: () =>
        void press(
          b,
          place,
          `${route}${route.includes("?") ? "&" : "?"}stop=1`,
          as,
          done,
        ),
    };
    if (scriptRuns(b)) {
      openQuestion(b, place, stops);
    } else {
      void press(b, place, route, as, done, stops);
    }
  }

  // Actions --------------------------------------------------------------------------------------
  function equipItem(tabName: "bag" | "bank", item: VaultItem) {
    gearAction(
      `${tabName} ${item.id}`,
      `/equip?item=${item.id}`,
      `equip ${item.id}`,
      `equip ${item.name}`,
      (reply) => formatEquipReport(reply, item.name, false),
    );
  }

  function toBankItem(item: VaultItem) {
    gearAction(
      `bag ${item.id}`,
      `/inventory/to-bank?item=${item.id}`,
      `bank ${item.id}`,
      `bank ${item.name}`,
      (reply) => formatMoveReport("bank", reply),
    );
  }

  function withdrawItem(item: VaultItem) {
    gearAction(
      `bank ${item.id}`,
      `/bank/to-inventory?item=${item.id}`,
      `withdraw ${item.id}`,
      `withdraw ${item.name}`,
      (reply) => formatMoveReport("bag", reply),
    );
  }

  function loadBank() {
    gearAction("load", "/bank/load", "load", "load the bank", (reply) => ({
      text: `The bank is loaded.${typeof reply.stoppedScript === "string" && reply.stoppedScript ? ` ${reply.stoppedScript} is stopped.` : ""}`,
    }));
  }

  function bankAcMisc() {
    gearAction(
      "sets",
      "/bank/deposit-ac-misc",
      "misc",
      "bank AC misc items",
      formatDepositAcMiscReport,
    );
  }

  function equipLoadout(set: LoadoutEntry) {
    gearAction(
      "sets",
      `/loadout/equip?name=${encodeURIComponent(set.id)}`,
      `set ${set.id}`,
      `equip ${set.name}`,
      (reply) => ({ ...formatEquipReport(reply, set.name, true), here: true }),
    );
  }

  async function saveLoadout() {
    const b = bot;
    const mine = sessionId;
    const to = await monitor.fill(
      "Save current loadout",
      "Save your currently equipped gear as a reusable loadout.",
      [
        {
          name: "name",
          label: "Name",
          type: "text",
          required: true,
          pattern: ".*\\S.*",
          maxLength: 64,
          className: "wide",
          defaultValue: b.snapshot?.class ?? "",
        },
        {
          name: "to",
          label: "Scope",
          type: "select",
          className: "pick",
          defaultValue: "account",
          options: [
            { value: "account", label: "This account" },
            { value: "army", label: "All accounts" },
          ],
        },
      ],
      "Save",
    );
    if (!to || !mounted || mine !== sessionId || !wasDrawn) return;
    const setName = String(to.name ?? "");
    const scope = String(to.to ?? "account");
    const runSave = (replace: boolean) => {
      const params = new URLSearchParams({ name: setName, to: scope });
      if (replace) params.set("replace", "1");
      return press(b, "sets", `/loadout/save?${params}`, "save", (reply) => {
        if (reply.saved === true) {
          return { text: `Saved loadout "${setName}".`, here: true };
        }
        if (reply.reason === "exists") {
          return { text: "" };
        }
        return {
          text: capSentence(reply.message ?? "Couldn't save loadout"),
          here: true,
          bad: true,
        };
      });
    };

    const reply = await runSave(false);
    if (reply?.reason !== "exists") return;
    if (!mounted || mine !== sessionId || !wasDrawn) {
      monitor.toast(
        `Couldn't save "${setName}": a loadout with that name already exists.`,
        { name: nameOf(b), bad: true },
      );
      return;
    }
    const ok = await monitor.ask(
      `Replace "${setName}"?`,
      `A loadout named ${setName} already exists. Overwrite it with your currently equipped gear?`,
      "Replace",
    );
    if (ok && mounted && mine === sessionId && wasDrawn) {
      void runSave(true);
    }
  }

  function pickupDrop(item: VaultItem) {
    void press(
      bot,
      `drop ${item.id}`,
      `/drops/pickup?id=${item.id}`,
      `take ${item.id}`,
      formatSinglePickupReport,
    );
  }

  function pickupAllDrops() {
    void press(bot, "drops", "/drops/pickup-all", "take-all", (reply) =>
      formatDropReport("picked up", reply),
    );
  }

  async function rejectAllDrops() {
    const b = bot;
    const items = dropsRead.value?.items ?? [];
    const mine = sessionId;
    if (items.length === 0) return;
    const ok = await monitor.ask(
      `Reject ${plural(items.length, "drop")}?`,
      `${formatNamesList(items.map((i) => i.name), 12)}. Rejected drops are gone permanently.`,
      "Reject",
      true,
    );
    if (!ok || !mounted || mine !== sessionId || !wasDrawn) return;
    void press(
      b,
      "drops",
      `/drops/reject-all?ids=${items.map((i) => i.id).join(",")}`,
      "reject",
      (reply) => formatDropReport("rejected", reply),
    );
  }

  function questResultReport(
    done: (reply: CommandReply) => string,
  ): (reply: CommandReply) => VaultActionReport {
    return (reply) =>
      reply.done === true
        ? { text: done(reply) }
        : {
            text: capSentence(reply.message ?? "Quest action failed"),
            here: true,
            bad: true,
            of: typeof reply.name === "string" ? reply.name : "",
          };
  }

  async function handInQuest(q: QuestEntry) {
    const b = bot;
    const mine = sessionId;
    const reply = await press(
      b,
      `quest ${q.id}`,
      `/quests/complete?id=${q.id}`,
      `hand-in ${q.id}`,
      questResultReport((r) => `Turned in ${String(r.name ?? q.name)}.`),
    );
    if (
      mounted &&
      mine === sessionId &&
      reply?.reason === "refused" &&
      q.rewards.length > 1
    ) {
      choosingQuestId = q.id;
      chosenRewardId = q.rewards[0].id;
    }
  }

  function handInQuestForReward(q: QuestEntry) {
    const b = bot;
    const mine = sessionId;
    void press(
      b,
      `quest ${q.id}`,
      `/quests/complete?id=${q.id}&reward=${chosenRewardId}`,
      `hand-in-for ${q.id}`,
      questResultReport((r) => {
        if (mounted && mine === sessionId && choosingQuestId === q.id) {
          choosingQuestId = null;
        }
        return `Turned in ${String(r.name ?? q.name)}.`;
      }),
    );
  }

  async function abandonQuest(q: QuestEntry) {
    const b = bot;
    const mine = sessionId;
    const ok = await monitor.ask(
      `Abandon ${q.name}?`,
      "Progress and temporary quest items may be lost.",
      "Abandon",
      true,
    );
    if (!ok || !mounted || mine !== sessionId || !wasDrawn) return;
    void press(
      b,
      `quest ${q.id}`,
      `/quests/abandon?id=${q.id}`,
      `abandon ${q.id}`,
      questResultReport((r) => `Abandoned ${String(r.name ?? q.name)}.`),
    );
  }

  function stopRepeatingQuest(id: number) {
    void press(
      bot,
      `quest ${id}`,
      `/quest/unregister?id=${id}`,
      `manual ${id}`,
      () => ({
        text: "Auto-repeat disabled. The quest may still be active.",
      }),
    );
  }

  async function lookupQuest(event: SubmitEvent) {
    event.preventDefault();
    if (lookup.asking) return;
    const idStr = lookup.id.trim();
    lookup.found = null;
    lookup.problem = "";
    if (!/^\d+$/.test(idStr) || !Number(idStr) || !Number.isSafeInteger(Number(idStr))) {
      lookup.problem = "Enter a numeric Quest ID (from the wiki or a script).";
      questInputEl?.focus();
      return;
    }
    if (lookupController) lookupController.abort();
    const controller = new AbortController();
    lookupController = controller;
    const mine = sessionId;
    const targetBotId = bot.id;
    lookup.asking = true;
    try {
      const rawReply = await getJson<unknown>(
        botPath(targetBotId, `/quests/data?id=${Number(idStr)}`),
        controller.signal,
      );
      if (controller.signal.aborted || !mounted || mine !== sessionId) return;
      if (lookup.id.trim() !== idStr) return;
      const found = tidyQuestLookup(rawReply);
      if (found) {
        lookup.found = found;
      } else {
        lookup.problem = `Quest ${idStr} was not found.`;
      }
    } catch (err) {
      if (controller.signal.aborted || !mounted || mine !== sessionId) return;
      if (lookup.id.trim() === idStr) {
        const msg = err instanceof Error ? err.message : String(err);
        lookup.problem = `Couldn't look up quest: ${capSentence(msg)}`;
      }
    } finally {
      if (lookupController === controller) lookupController = null;
      if (mounted && mine === sessionId) {
        lookup.asking = false;
      }
    }
  }

  async function acceptLookedUpQuest(q: QuestLookupResult) {
    const mine = sessionId;
    const reply = await press(
      bot,
      "accept",
      `/quests/accept?id=${q.id}`,
      `accept ${q.id}`,
      (r) =>
        r.done === true
          ? { text: `Accepted ${String(r.name ?? q.name)}.`, here: true }
          : {
              text: capSentence(r.message ?? "Couldn't accept quest"),
              here: true,
              bad: true,
            },
    );
    if (
      reply?.done === true &&
      mounted &&
      mine === sessionId &&
      lookup.found?.id === q.id
    ) {
      lookup.id = "";
      lookup.found = null;
    }
  }

  async function repeatLookedUpQuest(q: QuestLookupResult) {
    const mine = sessionId;
    const reply = await press(
      bot,
      "accept",
      `/quest/register?id=${q.id}`,
      `repeat ${q.id}`,
      () => ({
        text: `${q.name || `Quest ${q.id}`} is now set to auto-repeat.`,
        here: true,
      }),
    );
    if (reply && mounted && mine === sessionId && lookup.found?.id === q.id) {
      lookup.id = "";
      lookup.found = null;
    }
  }

  // Derived view models --------------------------------------------------------------------------
  let tabCounts = $derived.by<Record<VaultTab, string>>(() => {
    if (!snap) return { bag: "", bank: "", drops: "0", quests: "0" };
    const nowMs = monitor.state?.now ?? Date.now();
    const bankVal = bankRead.value;
    const readyCount =
      (activeTab === "quests" ||
        questsRead.key === vaultReadKey("quests", snap)) &&
      questsRead.value
        ? questsRead.value.list.filter((q) => q.ready).length
        : 0;
    return {
      bag: snap.inventory.slots
        ? `${fmt(snap.inventory.used)} / ${fmt(snap.inventory.slots)}`
        : "",
      bank: !bankVal
        ? ""
        : bankAge(bankVal.asOf, nowMs) ||
          (bankVal.loaded ? "" : "not loaded"),
      drops: fmt(snap.pendingDrops ?? 0),
      quests: readyCount
        ? `${fmt(readyCount)} ready`
        : fmt((snap.quests ?? []).length),
    };
  });

  let bagListed = $derived(
    bagRead.value ? filterAndSortItems(bagRead.value, bagFilter) : [],
  );

  let bankListed = $derived(
    bankRead.value ? filterAndSortItems(bankRead.value.items, bankFilter) : [],
  );

  let loadoutGroups = $derived.by(() => {
    const sets = setsRead.value?.list ?? [];
    return LOADOUT_SOURCES.map(([source, label]) => ({
      source,
      label,
      items: sets.filter((s) => s.source === source),
    })).filter((g) => g.items.length > 0);
  });

  let sortedTemp = $derived(
    dropsRead.value ? [...dropsRead.value.temp].sort(byItemName) : [],
  );

  let dropPolicyText = $derived.by(() => {
    const v = dropsRead.value;
    if (!v) return "";
    if (v.all) return "Accept All Drops is on — Turu picks up everything.";
    if (v.none) return "Reject All Drops is on — Turu rejects unlisted drops.";
    return [
      v.ac && "Accept AC Drops is on.",
      v.takes.length > 0 &&
        `The script automatically picks up ${formatNamesList(v.takes)}${v.rest ? " and rejects the rest" : ""}.`,
    ]
      .filter(Boolean)
      .join(" ");
  });

  let sortedQuests = $derived.by(() => {
    const v = questsRead.value;
    if (!v) {
      return {
        active: [] as QuestEntry[],
        orphanAuto: [] as number[],
        autoSet: new Set<number>(),
      };
    }
    const active = [...v.list].sort(
      (a, b) => Number(b.ready) - Number(a.ready) || byItemName(a, b),
    );
    const activeIds = new Set(active.map((q) => q.id));
    const orphanAuto = v.auto.filter((id) => !activeIds.has(id));
    return { active, orphanAuto, autoSet: new Set(v.auto) };
  });

  let lookupMeta = $derived.by(() => {
    const found = lookup.found;
    if (!found) return "";
    const asks = [
      found.level > 1 && `level ${found.level}`,
      found.member && "members only",
    ]
      .filter(Boolean)
      .join(", ");
    return [`Quest ${found.id}`, asks, formatNamesList(found.needs)]
      .filter(Boolean)
      .join(" · ");
  });

  const BAG_KINDS = VAULT_KINDS;
  const BANK_KINDS = VAULT_KINDS.filter(([id]) => id !== "equipped");

  let bankStatusText = $derived.by(() => {
    const v = bankRead.value;
    if (!v) return "";
    const age = bankAge(v.asOf, monitor.state?.now ?? Date.now());
    if (v.loaded) {
      return `${fmt(v.used)}${v.slots ? ` / ${fmt(v.slots)}` : ""} slots used. Loaded ${age || "this session"}.`;
    }
    if (age) {
      return `Showing wearable items cached ${age}. Click Load bank to see everything.`;
    }
    return "Your bank hasn't been loaded yet. Click Load bank to open and read it.";
  });
</script>

{#snippet vaultAct(
  name: string,
  label: string,
  onclick: () => void,
  opts: { look?: "" | "pri" | "dan"; about?: string } = {},
)}
  <button
    type="button"
    class={`btn ${opts.look ?? ""}`.trim()}
    data-key={name}
    data-act={name}
    aria-label={opts.about || undefined}
    aria-busy={commands.sentAt(bot.id, "", name) != null ? "true" : undefined}
    onclick={() => {
      if (commands.sentAt(bot.id, "", name) == null) onclick();
    }}
  >
    <span>{label}</span>
  </button>
{/snippet}

{#snippet renderSaid(place: string)}
  <p
    class={`said${liveSaid(place)?.bad ? " bad" : ""}`}
    role="status"
    data-key={`said ${place}`}
  >
    {liveSaid(place)?.text ?? ""}
  </p>
{/snippet}

{#snippet renderQuestion(place: string)}
  {#if question?.place === place}
    <div
      class="stops"
      role="group"
      aria-label={question.title}
      data-key="question"
    >
      <p>
        <b>{question.title}</b>
        <span>{question.text}</span>
      </p>
      <div class="acts">
        <button
          type="button"
          class="btn"
          data-act="no"
          onclick={cancelQuestion}
        >
          Cancel
        </button>
        <button
          type="button"
          class="btn pri"
          data-act="yes"
          onclick={confirmQuestion}
        >
          {question.ok}
        </button>
      </div>
    </div>
  {/if}
{/snippet}

{#snippet renderUnder(place: string, names: readonly string[])}
  {#if question?.place === place}
    {@render renderQuestion(place)}
  {:else if liveSaid(place)}
    <p class={`said${liveSaid(place)!.bad ? " bad" : ""}`} role="alert">
      {liveSaid(place)!.text}
    </p>
  {:else if isSlow(names)}
    <p class="said" role="status">Waiting for {machineOf(bot)}</p>
  {/if}
{/snippet}

{#snippet renderProblem(name: VaultReadName, what: string, problemText: string)}
  {#if problemText}
    <p class="said bad" role="status">
      Couldn't load {what}: {capSentence(problemText)}{" "}
      <button
        type="button"
        class="link"
        data-again={name}
        onclick={() => invalidateReads([name])}
      >
        Try again
      </button>
    </p>
  {/if}
{/snippet}

{#snippet renderWaiting(what: string)}
  <div class="waiting" role="status" aria-label={`Reading ${what}`}>
    <i></i><i></i><i></i>
  </div>
{/snippet}

{#snippet itemList(
  name: "bag" | "bank",
  allItems: readonly VaultItem[],
  filtered: readonly VaultItem[],
  filter: VaultListFilter,
)}
  <div class="narrow" data-key="narrow">
    <label class="search">
      <Icon name="search" />
      <span class="sr">Search {name}</span>
      <input
        type="search"
        data-vault="q"
        bind:value={filter.q}
        placeholder={`Search ${name}`}
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <label class="order">
      <span class="sr">Sort by</span>
      <select
        data-vault="order"
        bind:value={filter.order}
      >
        {#each Object.entries(VAULT_ORDERS) as [id, [label]] (id)}
          <option value={id as VaultSortOrder}>{label}</option>
        {/each}
      </select>
    </label>
    <div class="chips" role="group" aria-label="Category">
      {#each name === "bag" ? BAG_KINDS : BANK_KINDS as [id, label] (id)}
        <button
          type="button"
          data-key={id}
          data-act={`kind ${id}`}
          aria-pressed={id === filter.kind}
          onclick={() => (filter.kind = id as VaultItemKind)}
        >
          {label}
        </button>
      {/each}
    </div>
  </div>
  {#if filtered.length > 0}
    <ul class="items" data-key="items">
      {#each filtered as item (`${name}:${item.id}`)}
        <li data-key={`${name} ${item.id}`}>
          <b>{item.name}</b>
          <span>{itemAbout(item)}</span>
          <em>{itemAmount(item)}</em>
          <div class="acts">
            {#if name === "bag"}
              {#if item.equipped}
                <span class="worn">Equipped</span>
              {:else if mayAct}
                {#if item.slot}
                  {@render vaultAct(
                    `equip ${item.id}`,
                    "Equip",
                    () => equipItem("bag", item),
                    { about: `Equip ${item.name}` },
                  )}
                {/if}
                {@render vaultAct(
                  `bank ${item.id}`,
                  "To bank",
                  () => toBankItem(item),
                  { about: `${item.name} to the bank` },
                )}
              {/if}
            {:else if mayAct}
              {#if item.slot}
                {@render vaultAct(
                  `equip ${item.id}`,
                  "Equip",
                  () => equipItem("bank", item),
                  { about: `Equip ${item.name}` },
                )}
              {/if}
              {@render vaultAct(
                `withdraw ${item.id}`,
                "To bag",
                () => withdrawItem(item),
                { about: `${item.name} to the bag` },
              )}
            {/if}
          </div>
          {@render renderUnder(`${name} ${item.id}`, [
            `equip ${item.id}`,
            `bank ${item.id}`,
            `withdraw ${item.id}`,
          ])}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="quiet" data-key="none">
      {#if allItems.length === 0}
        {name === "bag" ? "Your bag is empty." : "Your bank is empty."}
      {:else if filter.q.trim()}
        No items in your {name} match “{filter.q.trim()}”.
      {:else}
        No {name} items in this category.
      {/if}
    </p>
  {/if}
{/snippet}

{#if !bot.online}
  <p class="quiet">
    This bot is offline{bot.lastSeen && monitor.state
      ? ` (last seen ${span(monitor.state.now - bot.lastSeen)} ago)`
      : ""}. Bag and bank data will be available once it's running again.
  </p>
{:else if snap?.state === "loggedOut"}
  <section>
    <h3>Logged out</h3>
    <p class="quiet">Log in to view bag, bank, drops, and quests.</p>
    {#if mayAct}
      <CommandButton {bot} command={LOGIN} />
    {/if}
  </section>
{:else if !isDrawn || !snap}
  <p class="quiet">The game isn't loaded yet.</p>
{:else}
  <div class="tabs" role="tablist" aria-label="Vault" data-key="tabs">
    {#each VAULT_TABS as [id, label] (id)}
      <button
        type="button"
        role="tab"
        id={`vault-${id}`}
        data-key={id}
        data-vault-tab={id}
        aria-selected={id === activeTab}
        aria-controls="vaultBody"
        tabindex={id === activeTab ? 0 : -1}
        onclick={() => (monitor.botLook.vaultTab = id)}
      >
        <b>{label}</b>
        <span>{tabCounts[id]}</span>
      </button>
    {/each}
  </div>

  {#if whyReadOnly}
    <p class="aside" data-key="why">{whyReadOnly}</p>
  {/if}

  <div
    id="vaultBody"
    role="tabpanel"
    aria-labelledby={`vault-${activeTab}`}
    data-key={activeTab}
  >
    {#if activeTab === "bag"}
      <div class="loadouts" data-key="sets">
        <div>
          {#if loadoutGroups.length > 0}
            {#each loadoutGroups as group (group.source)}
              <div
                class="sets"
                data-key={group.label}
                role="group"
                aria-label={group.label}
              >
                <h3>{group.label}</h3>
                {#each group.items as set (set.id)}
                  {#if set.worn || !mayAct}
                    <span
                      class={`set${set.worn ? " worn" : ""}`}
                      data-key={set.id}
                      title={set.items.map((i) => i.name).join(", ")}
                    >
                      {#if set.worn}<Icon name="check" />{/if}
                      <span>{set.name}</span>
                      {#if missingLoadoutItems(set).length > 0}
                        <small>{missingLoadoutItems(set).length} missing</small>
                      {/if}
                      {#if set.worn}<span class="sr">, equipped</span>{/if}
                    </span>
                  {:else}
                    <button
                      type="button"
                      class="btn"
                      data-key={set.id}
                      data-act={`set ${set.id}`}
                      title={set.items.map((i) => i.name).join(", ")}
                      aria-busy={commands.sentAt(bot.id, "", `set ${set.id}`) !=
                      null
                        ? "true"
                        : undefined}
                      onclick={() => {
                        if (commands.sentAt(bot.id, "", `set ${set.id}`) == null)
                          equipLoadout(set);
                      }}
                    >
                      <span>{set.name}</span>
                      {#if missingLoadoutItems(set).length > 0}
                        <small>{missingLoadoutItems(set).length} missing</small>
                      {/if}
                    </button>
                  {/if}
                {/each}
              </div>
            {/each}
          {:else if !setsRead.value && !setsRead.problem}
            <div class="sets" data-key="none">
              <h3>Loadouts</h3>
              <p class="quiet" role="status">Loading…</p>
            </div>
          {:else if setsRead.value}
            <div class="sets" data-key="none">
              <h3>Loadouts</h3>
              <p class="quiet">
                No loadouts yet.{mayAct
                  ? " Use Save current to save your equipped gear."
                  : ""}
              </p>
            </div>
          {/if}
        </div>
        {#if mayAct}
          <div class="acts" data-key="acts">
            {@render vaultAct("save", "Save current", () => void saveLoadout())}
            {@render vaultAct("misc", "Bank AC misc", bankAcMisc)}
          </div>
        {/if}
      </div>

      {#if question?.place === "sets"}
        {@render renderQuestion("sets")}
      {:else}
        {@render renderSaid("sets")}
        {#if isSlow([
          "misc",
          "save",
          ...(setsRead.value?.list ?? []).map((s) => `set ${s.id}`),
        ])}
          <p class="said" role="status">Waiting for {machineOf(bot)}</p>
        {/if}
      {/if}
      {@render renderProblem("sets", "the loadouts", setsRead.problem)}
      {#each setsRead.value?.problems ?? [] as prob, i (`prob:${i}`)}
        <p class="said bad">{capSentence(prob)}</p>
      {/each}

      {@render renderProblem("bag", "the bag", bagRead.problem)}
      {#if bagRead.value}
        {@render itemList("bag", bagRead.value, bagListed, bagFilter)}
      {:else if !bagRead.problem}
        {@render renderWaiting("the bag")}
      {/if}
    {:else if activeTab === "bank"}
      {#if !bankRead.value}
        {#if bankRead.problem}
          {@render renderProblem("bank", "the bank", bankRead.problem)}
        {:else}
          {@render renderWaiting("the bank")}
        {/if}
      {:else}
        <div class="title" data-key="bank state">
          <p class="quiet">{bankStatusText}</p>
          {#if mayAct}
            {@render vaultAct(
              "load",
              bankRead.value.loaded ? "Reload" : "Load bank",
              loadBank,
              {
                look:
                  bankRead.value.loaded || bankRead.value.items.length > 0
                    ? ""
                    : "pri",
              },
            )}
          {/if}
        </div>
        {@render renderUnder("load", ["load"])}
        {@render renderProblem("bank", "it again", bankRead.problem)}
        {#if bankRead.value.loaded || bankRead.value.items.length > 0}
          {@render itemList("bank", bankRead.value.items, bankListed, bankFilter)}
        {/if}
      {/if}
    {:else if activeTab === "drops"}
      {#if !dropsRead.value}
        {#if dropsRead.problem}
          {@render renderProblem("drops", "the drops", dropsRead.problem)}
        {:else}
          {@render renderWaiting("the drops")}
        {/if}
      {:else}
        <section data-key="ground">
          <div class="title">
            <h3>Pending drops</h3>
            {#if mayAct && dropsRead.value.items.length > 0}
              <div class="acts">
                {@render vaultAct("take-all", "Pick up all", pickupAllDrops)}
                {@render vaultAct(
                  "reject",
                  "Reject all",
                  () => void rejectAllDrops(),
                  { look: "dan" },
                )}
              </div>
            {/if}
          </div>
          {@render renderSaid("drops")}
          {#if isSlow(["take-all", "reject"])}
            <p class="said" role="status">Waiting for {machineOf(bot)}</p>
          {/if}
          {@render renderProblem("drops", "drops", dropsRead.problem)}
          {#if dropsRead.value.items.length > 0}
            <ul class="items">
              {#each dropsRead.value.items as item (`drop:${item.id}`)}
                <li data-key={`drop ${item.id}`}>
                  <b>{item.name}</b>
                  <span>
                    {itemAbout(item)}{dropsRead.value.refused.has(item.id)
                      ? `${itemAbout(item) ? " · " : ""}refused last time`
                      : ""}
                  </span>
                  <em>{itemAmount(item)}</em>
                  <div class="acts">
                    {#if mayAct}
                      {@render vaultAct(
                        `take ${item.id}`,
                        "Pick up",
                        () => pickupDrop(item),
                        { about: `Pick up ${item.name}` },
                      )}
                    {/if}
                  </div>
                  {@render renderUnder(`drop ${item.id}`, [`take ${item.id}`])}
                </li>
              {/each}
            </ul>
          {:else}
            <p class="quiet">No pending drops.</p>
          {/if}
          {#if dropPolicyText}
            <p class="quiet">{dropPolicyText}</p>
          {/if}
        </section>

        <section data-key="temp">
          <h3>Temporary items</h3>
          {#if sortedTemp.length > 0}
            <ul class="items">
              {#each sortedTemp as item (`temp:${item.id}`)}
                <li data-key={`temp ${item.id}`}>
                  <b>{item.name}</b>
                  <span>{itemAbout(item)}</span>
                  <em>{itemAmount(item)}</em>
                  <div class="acts"></div>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="quiet">
              No temporary items. Quest items that disappear on logout will
              appear here.
            </p>
          {/if}
        </section>
      {/if}
    {:else if activeTab === "quests"}
      {#if !questsRead.value}
        {#if questsRead.problem}
          {@render renderProblem("quests", "quests", questsRead.problem)}
        {:else}
          {@render renderWaiting("quests")}
        {/if}
      {:else}
        <section data-key="doing">
          <h3>Active quests</h3>
          {@render renderProblem("quests", "quests", questsRead.problem)}
          {#if sortedQuests.active.length > 0}
            <ul class="quests">
              {#each sortedQuests.active as q (q.id)}
                <li data-key={`quest ${q.id}`}>
                  <div>
                    <b>{q.name}</b>{" "}
                    <small>{q.id}</small>{#if q.ready}<span class="ok ready">Ready</span>{/if}{#if sortedQuests.autoSet.has(q.id)}<small>Auto-repeat</small>{/if}
                  </div>
                  <div class="acts">
                    {#if mayAct}
                      {#if q.ready}
                        {@render vaultAct(
                          `hand-in ${q.id}`,
                          "Turn in",
                          () => void handInQuest(q),
                          { look: "pri", about: `Turn in ${q.name}` },
                        )}
                      {/if}
                      {#if sortedQuests.autoSet.has(q.id)}
                        {@render vaultAct(
                          `manual ${q.id}`,
                          "Stop repeating",
                          () => stopRepeatingQuest(q.id),
                          { about: `Stop repeating ${q.name}` },
                        )}
                      {/if}
                      {@render vaultAct(
                        `abandon ${q.id}`,
                        "Abandon",
                        () => void abandonQuest(q),
                        { about: `Abandon ${q.name}` },
                      )}
                    {/if}
                  </div>
                  <ul class="needed">
                    {#each q.needs as need, ni (`${q.id}:${ni}`)}
                      <li class={need.have >= need.quantity ? "ok" : undefined}>
                        <span>
                          {need.name}{#if need.temp}{" "}<small>(Temp)</small>{/if}
                        </span>
                        <em>{fmt(need.have)} / {fmt(need.quantity)}</em>
                      </li>
                    {/each}
                  </ul>
                  {#if mayAct && q.ready && choosingQuestId === q.id}
                    <div class="fields choose">
                      <label class="wide">
                        Choose a reward
                        <select
                          data-vault="reward"
                          value={String(chosenRewardId)}
                          onchange={(e) =>
                            (chosenRewardId = Number(e.currentTarget.value))}
                        >
                          {#each q.rewards as r (r.id)}
                            <option value={String(r.id)}>{r.name}</option>
                          {/each}
                        </select>
                      </label>
                      {@render vaultAct(
                        `hand-in-for ${q.id}`,
                        "Turn in",
                        () => handInQuestForReward(q),
                        { look: "pri" },
                      )}
                    </div>
                  {/if}
                  {@render renderUnder(`quest ${q.id}`, [
                    `hand-in ${q.id}`,
                    `hand-in-for ${q.id}`,
                    `abandon ${q.id}`,
                    `manual ${q.id}`,
                  ])}
                </li>
              {/each}
            </ul>
          {:else}
            <p class="quiet">No active quests.</p>
          {/if}

          {#each sortedQuests.orphanAuto as qid (qid)}
            <div class="title" data-key={`auto ${qid}`}>
              <p class="quiet">Quest {qid} is set to auto-repeat.</p>
              {#if mayAct}
                {@render vaultAct(`manual ${qid}`, "Stop repeating", () =>
                  stopRepeatingQuest(qid),
                )}
              {/if}
            </div>
            {@render renderUnder(`quest ${qid}`, [`manual ${qid}`])}
          {/each}
        </section>

        {#if mayAct}
          <section data-key="accept">
            <h3>Accept a quest</h3>
            <form
              id="quest"
              class="fields"
              novalidate
              onsubmit={(e) => void lookupQuest(e)}
            >
              <label class="pick">
                Quest ID
                <input
                  bind:this={questInputEl}
                  type="text"
                  inputmode="numeric"
                  data-vault="quest"
                  value={lookup.id}
                  placeholder="2857"
                  autocomplete="off"
                  maxlength="9"
                  oninput={(e) => {
                    lookup.id = e.currentTarget.value;
                    lookup.found = null;
                    lookup.problem = "";
                  }}
                />
              </label>
              <button
                type="submit"
                class="btn"
                aria-busy={lookup.asking ? "true" : undefined}
              >
                <span>Look up</span>
              </button>
            </form>
            {@render renderSaid("accept")}
            {#if lookup.problem}
              <p class="said bad" role="alert">{lookup.problem}</p>
            {/if}
            {#if lookup.found}
              <div
                class="stops"
                data-key="found"
                role="group"
                aria-label={lookup.found.name}
              >
                <p>
                  <b>{lookup.found.name}</b>
                  <span>{lookupMeta}</span>
                </p>
                <div class="acts">
                  {@render vaultAct(
                    `repeat ${lookup.found.id}`,
                    "Auto-repeat",
                    () => lookup.found && void repeatLookedUpQuest(lookup.found),
                  )}
                  {@render vaultAct(
                    `accept ${lookup.found.id}`,
                    "Accept",
                    () => lookup.found && void acceptLookedUpQuest(lookup.found),
                    { look: "pri" },
                  )}
                </div>
              </div>
              {#if isSlow([`accept ${lookup.found.id}`, `repeat ${lookup.found.id}`])}
                <p class="said" role="status">Waiting for {machineOf(bot)}</p>
              {/if}
            {:else if !lookup.problem}
              <p class="quiet">
                We look up the quest name first because the game disconnects if
                you accept an invalid ID. Auto-repeat accepts and turns in the
                quest automatically.
              </p>
            {/if}
          </section>
        {/if}
      {/if}
    {/if}
  </div>
{/if}
