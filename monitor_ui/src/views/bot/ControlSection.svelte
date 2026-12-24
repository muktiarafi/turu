<script module lang="ts">
  import { loadPacketHistory } from "../../lib/control";
  import type { RawPacketHistoryItem } from "../../lib/types";

  // Preserve disclosure states and packet history across section unmounts & bot switches, matching control.js.
  let savedMoreOpen = false;
  let savedRawOpen = false;
  let savedRawHistory: RawPacketHistoryItem[] | null = null;

  function getInitialRawHistory(): RawPacketHistoryItem[] {
    if (savedRawHistory === null) {
      savedRawHistory = loadPacketHistory();
    }
    return savedRawHistory;
  }
</script>

<script lang="ts">
  import { untrack } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import Bar from "../../components/Bar.svelte";
  import CommandButton from "../../components/CommandButton.svelte";
  import Icon from "../../components/Icon.svelte";
  import MapName from "../../components/MapName.svelte";
  import { botPath, getJson } from "../../lib/api";
  import { commands, SLOW_MS } from "../../lib/commands.svelte";
  import {
    DAILY_SWITCHES,
    MORE_SWITCHES,
    NUMBER_OPTIONS,
    type NumberOptionSpec,
  } from "../../lib/contracts";
  import {
    canRawPackets,
    defaultPad,
    groupMonsters,
    isJumpMode,
    isRecord,
    PADS,
    parseNumberOption,
    RAW_KINDS,
    recordPacketHistory,
    sameText,
    savePacketHistory,
    sentence,
    tidyBar,
    tidyMap,
    tidyOptions,
  } from "../../lib/control";
  import { fmt } from "../../lib/format";
  import {
    appliesTo,
    AUTO,
    AUTO_STOP,
    can,
    HOUSE,
    HUNT,
    inGame,
    LOGIN,
    LOGOUT,
    machineOf,
    MANUAL_RELEASE,
    RELOGIN,
    roomless,
    scriptRuns,
    STOP,
    type CommandDef,
  } from "../../lib/model";
  import { monitor } from "../../lib/state.svelte";
  import type {
    BotEntry,
    CommandReply,
    GameOptionsMap,
    MapReadData,
    RawPacketTarget,
    SkillSlot,
  } from "../../lib/types";

  type ControlFragment =
    | { readonly kind: "text"; readonly text: string }
    | { readonly kind: "boldPriv"; readonly text: string }
    | { readonly kind: "map"; readonly map: string };

  interface ControlSaid {
    readonly fragments: readonly ControlFragment[];
    readonly bad: boolean;
    readonly until: number;
  }

  interface ReadSlot<T> {
    key: string | null;
    of: string | null;
    asking: string | null;
    turn: number;
    value: T | null;
    problem: string;
  }

  const EMPTY_SKILLS: readonly SkillSlot[] = [1, 2, 3, 4, 5].map((slot) => ({
    slot,
    name: "",
    empty: true,
  }));

  function unread<T>(): ReadSlot<T> {
    return {
      key: null,
      of: null,
      asking: null,
      turn: 0,
      value: null,
      problem: "",
    };
  }

  function textFrag(text: string): ControlFragment[] {
    return [{ kind: "text", text }];
  }

  let { bot }: { bot: BotEntry } = $props();

  // Persistent disclosure & packet history state -------------------------------------------------
  let moreOpen = $state(savedMoreOpen);
  let rawOpen = $state(savedRawOpen);
  let rawHistory = $state<RawPacketHistoryItem[]>(getInitialRawHistory());

  // Per-bot read slots ---------------------------------------------------------------------------
  let mapRead = $state<ReadSlot<MapReadData>>(unread());
  let barRead = $state<ReadSlot<readonly SkillSlot[]>>(unread());
  let optionsRead = $state<ReadSlot<GameOptionsMap>>(unread());

  let mapRetryTick = $state(0);
  let barRetryTick = $state(0);
  let optionsRetryTick = $state(0);

  // Per-bot form & interaction state -------------------------------------------------------------
  let form = $state<{
    map: string;
    cell: string;
    pad: string | null;
    player: string;
    monster: string;
  }>({ map: "", cell: "", pad: null, player: "", monster: "" });

  let olderJoin = $state<{ map: string; cell: string; pad: string }>({
    map: "",
    cell: "",
    pad: "",
  });

  let raw = $state<{
    target: RawPacketTarget;
    kind: string;
    packet: string;
  }>({ target: "server", kind: "String", packet: "" });

  let said = new SvelteMap<string, ControlSaid>();
  let sending = new SvelteMap<string, unknown>();
  let typed = new SvelteMap<string, string>();

  // Element refs for validation focus ------------------------------------------------------------
  let moveCellEl: HTMLSelectElement | HTMLInputElement | undefined = $state();
  let gotoPlayerEl: HTMLInputElement | undefined = $state();
  let rawPacketEl: HTMLInputElement | undefined = $state();
  let olderMapEl: HTMLInputElement | undefined = $state();

  // Imperative lifecycle & abort guards ----------------------------------------------------------
  let sessionId = 0;
  let activeBotId: string | null = null;
  let wasDrawn = false;
  let mounted = true;
  let controllers: Record<"map" | "bar" | "options", AbortController | null> = {
    map: null,
    bar: null,
    options: null,
  };

  function abortSlot(name: "map" | "bar" | "options") {
    const c = controllers[name];
    if (c) {
      c.abort();
      controllers[name] = null;
    }
  }

  function abortAll() {
    abortSlot("map");
    abortSlot("bar");
    abortSlot("options");
  }

  function resetBotState() {
    abortAll();
    mapRead = unread();
    barRead = unread();
    optionsRead = unread();
    form = { map: "", cell: "", pad: null, player: "", monster: "" };
    olderJoin = { map: "", cell: "", pad: "" };
    raw = { target: "server", kind: "String", packet: "" };
    said.clear();
    sending.clear();
    typed.clear();
  }

  function invalidateSlot(name: "map" | "bar" | "options") {
    abortSlot(name);
    if (name === "map") {
      mapRead = {
        ...mapRead,
        key: null,
        asking: null,
        turn: mapRead.turn + 1,
      };
      mapRetryTick += 1;
    } else if (name === "bar") {
      barRead = {
        ...barRead,
        key: null,
        asking: null,
        turn: barRead.turn + 1,
      };
      barRetryTick += 1;
    } else {
      optionsRead = {
        ...optionsRead,
        key: null,
        asking: null,
        turn: optionsRead.turn + 1,
      };
      optionsRetryTick += 1;
    }
  }

  // Derived capabilities & live state ------------------------------------------------------------
  let botId = $derived(bot.id);
  let snap = $derived(bot.snapshot);
  let isDrawn = $derived(inGame(bot));
  let whyReadOnly = $derived(monitor.readOnlyOf(bot));
  let canGoto = $derived(can(bot, "goto", monitor.hostCapabilities));
  let canMove = $derived(can(bot, "move", monitor.hostCapabilities));
  let canFight = $derived(can(bot, "fight", monitor.hostCapabilities));
  let canAuto = $derived(can(bot, "auto", monitor.hostCapabilities));
  let canGameOptions = $derived(
    can(bot, "gameOptions", monitor.hostCapabilities),
  );
  let allowRaw = $derived(canRawPackets(bot, monitor.hostCapabilities));

  let canQueryGame = $derived(
    bot.online &&
      snap != null &&
      (snap.state === "playing" || snap.state === "dead") &&
      !snap.relogging,
  );

  let mapKey = $derived(
    canQueryGame && (canGoto || canFight) && !whyReadOnly && snap
      ? `${snap.map} ${snap.roomId ?? ""}`
      : null,
  );

  let barKey = $derived(
    canQueryGame && canFight && !whyReadOnly && snap
      ? `${snap.class ?? ""}`
      : null,
  );

  let optionsKey = $derived.by(() => {
    if (!canQueryGame || !canGameOptions || !snap || sending.size > 0) {
      return null;
    }
    const early = snap.script.running && (snap.stats.runSeconds ?? 0) < 10;
    return `${snap.script.running} ${early} ${snap.auto ?? ""}`;
  });

  function clearAsking(name: "map" | "bar" | "options") {
    abortSlot(name);
    if (name === "map" && mapRead.asking != null) {
      mapRead = { ...mapRead, asking: null };
    } else if (name === "bar" && barRead.asking != null) {
      barRead = { ...barRead, asking: null };
    } else if (name === "options" && optionsRead.asking != null) {
      optionsRead = { ...optionsRead, asking: null };
    }
  }

  // Bot switch / re-entry lifecycle --------------------------------------------------------------
  $effect(() => {
    const id = botId;
    const drawn = isDrawn;
    untrack(() => {
      mounted = true;
      const switched = activeBotId !== id;
      const reopened = drawn && !wasDrawn;
      wasDrawn = drawn;
      if (switched) {
        sessionId += 1;
        activeBotId = id;
        resetBotState();
      } else if (!drawn) {
        clearAsking("map");
        clearAsking("bar");
        clearAsking("options");
      } else if (reopened) {
        invalidateSlot("map");
        invalidateSlot("bar");
        invalidateSlot("options");
      }
    });
  });

  // Abort everything on unmount ------------------------------------------------------------------
  $effect(() => {
    return () => {
      mounted = false;
      sessionId += 1;
      abortAll();
    };
  });

  // On-demand reads with AbortController ---------------------------------------------------------
  function runRead<T>(
    name: "map" | "bar" | "options",
    id: string,
    route: string,
    key: string,
    tidy: (raw: unknown) => T,
    getSlot: () => ReadSlot<T>,
    setSlot: (next: ReadSlot<T>) => void,
  ) {
    const slot = getSlot();
    if (slot.key === key || slot.asking === key) return;
    abortSlot(name);
    const mine = sessionId;
    const turn = slot.turn + 1;
    const controller = new AbortController();
    controllers[name] = controller;
    // Clear stale map cells or skill bar when changing map/class; keep options until refreshed.
    const nextValue =
      name !== "options" && slot.of !== key ? null : slot.value;
    setSlot({
      ...slot,
      asking: key,
      turn,
      value: nextValue,
    });

    void getJson<unknown>(botPath(id, route), controller.signal)
      .then((rawReply) => ({ value: tidy(rawReply), problem: "" }))
      .catch((err) => ({
        value: null as T | null,
        problem: err instanceof Error ? err.message : String(err),
      }))
      .then(({ value, problem }) => {
        if (controllers[name] === controller) controllers[name] = null;
        if (controller.signal.aborted || !mounted || mine !== sessionId) return;
        const current = getSlot();
        if (turn !== current.turn) return;
        setSlot({
          ...current,
          key,
          asking: null,
          problem,
          value: value ?? current.value,
          of: value ? key : current.of,
        });
      });
  }

  $effect(() => {
    const id = botId;
    const key = mapKey;
    void mapRetryTick;
    untrack(() => {
      if (!key) {
        clearAsking("map");
        return;
      }
      runRead(
        "map",
        id,
        "/map",
        key,
        tidyMap,
        () => mapRead,
        (next) => (mapRead = next),
      );
    });
  });

  $effect(() => {
    const id = botId;
    const key = barKey;
    void barRetryTick;
    untrack(() => {
      if (!key) {
        clearAsking("bar");
        return;
      }
      runRead(
        "bar",
        id,
        "/skills/bar",
        key,
        tidyBar,
        () => barRead,
        (next) => (barRead = next),
      );
    });
  });

  $effect(() => {
    const id = botId;
    const key = optionsKey;
    void optionsRetryTick;
    untrack(() => {
      if (!key) {
        clearAsking("options");
        return;
      }
      runRead(
        "options",
        id,
        "/game/options",
        key,
        tidyOptions,
        () => optionsRead,
        (next) => (optionsRead = next),
      );
    });
  });

  // Inline feedback helpers ----------------------------------------------------------------------
  function tell(
    place: string,
    fragments: readonly ControlFragment[] | string,
    bad = false,
  ) {
    const list =
      typeof fragments === "string"
        ? fragments
          ? textFrag(fragments)
          : []
        : fragments;
    if (list.length > 0) {
      said.set(place, {
        fragments: list,
        bad,
        until: performance.now() + (bad ? 15_000 : 7_000),
      });
    } else {
      said.delete(place);
    }
  }

  function liveSaid(place: string): ControlSaid | null {
    const entry = said.get(place);
    if (!entry) return null;
    if (monitor.nowPerf > entry.until) return null;
    return entry;
  }

  function isSlowGroup(
    entries: readonly (readonly [string, string])[],
  ): boolean {
    for (const [route, as] of entries) {
      const at = commands.sentAt(bot.id, route, as);
      if (at != null && monitor.nowPerf - at > SLOW_MS) return true;
    }
    return false;
  }

  async function press(
    id: string,
    place: string,
    route: string,
    done: (reply: CommandReply) => readonly ControlFragment[] | string,
    opts: { payload?: unknown; as?: string } = {},
  ): Promise<CommandReply | null> {
    const mine = sessionId;
    if (activeBotId === id) tell(place, "");
    try {
      const reply = await commands.send(id, route, opts.payload, true, opts.as);
      if (reply && mounted && mine === sessionId) {
        tell(place, done(reply));
      }
      return reply;
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (mounted && mine === sessionId && wasDrawn) {
        tell(place, sentence(message), true);
      } else {
        commands.say(id, message, true);
      }
      return null;
    }
  }

  // Move -----------------------------------------------------------------------------------------
  let jumping = $derived(
    snap != null &&
      isJumpMode(
        form.map,
        snap.map,
        commands.sentAt(bot.id, "/map/join") != null,
      ),
  );

  let mapCells = $derived(mapRead.value?.cells ?? []);
  let chosenCell = $derived(mapCells.includes(form.cell) ? form.cell : "");
  let padValue = $derived(defaultPad(form.cell, form.pad, jumping));

  let moveBtnRoute = $derived(jumping ? "/map/jump" : "/map/join");
  let moveBtnLabel = $derived(jumping ? "Jump" : "Join");
  let moveBtnSent = $derived(commands.sentAt(bot.id, moveBtnRoute));
  let moveBtnSlow = $derived(
    moveBtnSent != null && monitor.nowPerf - moveBtnSent > SLOW_MS,
  );
  let gotoSent = $derived(commands.sentAt(bot.id, "/player/goto"));
  let gotoSlow = $derived(
    gotoSent != null && monitor.nowPerf - gotoSent > SLOW_MS,
  );
  let olderJoinSent = $derived(commands.sentAt(bot.id, "/map/join"));
  let olderJoinSlow = $derived(
    olderJoinSent != null && monitor.nowPerf - olderJoinSent > SLOW_MS,
  );

  function handleMapInput(event: Event) {
    const nextMap = (event.currentTarget as HTMLInputElement).value;
    const prevJump = jumping;
    form.map = nextMap;
    if (snap) {
      const nextJump = isJumpMode(
        nextMap,
        snap.map,
        commands.sentAt(bot.id, "/map/join") != null,
      );
      if (nextJump !== prevJump) {
        form.cell = "";
        form.pad = null;
      }
    }
  }

  function handleCellEdit(value: string) {
    form.cell = value;
    if (sameText(value, "Enter")) {
      form.pad = null;
    }
  }

  async function submitMove(event: SubmitEvent) {
    event.preventDefault();
    if (!snap || commands.sentAt(bot.id, moveBtnRoute) != null) return;
    const jump = jumping;
    const mapText = form.map.trim();
    const cell =
      jump && !mapCells.includes(form.cell) ? "" : form.cell.trim();
    const pad = defaultPad(cell, form.pad, jump);

    if (jump && !cell) {
      tell("move", "Choose a cell to jump to, or enter another map to join.");
      moveCellEl?.focus();
      return;
    }

    const params = new URLSearchParams();
    if (!jump) params.set("map", mapText);
    if (cell) params.set("cell", cell);
    params.set("pad", pad);

    const mine = sessionId;
    const reply = await press(
      bot.id,
      "move",
      `/map/${jump ? "jump" : "join"}?${params}`,
      (r) => {
        const replyMap = String(r.map ?? "");
        const replyCell = String(r.cell ?? "");
        const there =
          (jump || sameText(replyMap, roomless(mapText))) &&
          sameText(replyCell, cell || "Enter");
        return [
          { kind: "text", text: there ? "Moved to " : "Ended up in " },
          { kind: "map", map: replyMap },
          { kind: "text", text: `, ${replyCell}.` },
        ];
      },
    );

    if (
      reply &&
      mounted &&
      mine === sessionId &&
      !jump &&
      form.map.trim() === mapText &&
      sameText(reply.map, roomless(mapText))
    ) {
      form.map = "";
      form.cell = "";
      form.pad = null;
    }
  }

  function submitGoto(event: SubmitEvent) {
    event.preventDefault();
    if (commands.sentAt(bot.id, "/player/goto") != null) return;
    const name = form.player.trim();
    if (!name) {
      gotoPlayerEl?.focus();
      return;
    }
    void press(
      bot.id,
      "goto",
      `/player/goto?name=${encodeURIComponent(name)}`,
      () => [
        { kind: "text", text: "Going to " },
        { kind: "boldPriv", text: name },
        { kind: "text", text: " (only works if they're on the same server)." },
      ],
    );
  }

  async function submitOlderJoin(event: SubmitEvent) {
    event.preventDefault();
    const targetBot = bot;
    if (commands.sentAt(targetBot.id, "/map/join") != null) return;
    const mapVal = olderJoin.map.trim();
    if (!mapVal) {
      olderMapEl?.focus();
      return;
    }
    const params = new URLSearchParams({ map: mapVal });
    if (olderJoin.cell.trim()) params.set("cell", olderJoin.cell.trim());
    if (olderJoin.pad.trim()) params.set("pad", olderJoin.pad.trim());
    const reply = await commands.run(targetBot, {
      label: "Join",
      route: `/map/join?${params}`,
      look: "",
    });
    if (reply) {
      commands.say(targetBot.id, `Joined ${roomless(mapVal)}.`);
    }
  }

  // Fight & Skills -------------------------------------------------------------------------------
  let monsterGroups = $derived(
    snap ? groupMonsters(mapRead.value?.monsters ?? [], snap.cell) : new Map(),
  );
  let chosenMonster = $derived(
    monsterGroups.has(form.monster) ? form.monster : "",
  );
  let monstersHere = $derived(
    [...monsterGroups].filter(([, at]) => at.here.length > 0),
  );
  let monstersElsewhere = $derived(
    [...monsterGroups].filter(([, at]) => at.here.length === 0),
  );

  let canStartAuto = $derived(
    appliesTo(AUTO.route, bot, monitor.hostCapabilities),
  );

  let skillSlots = $derived(barRead.value ?? EMPTY_SKILLS);
  let skillsSlow = $derived(
    isSlowGroup(skillSlots.map((s) => ["/skills/use", `skill ${s.slot}`])),
  );

  function missedReply(reply: CommandReply): string {
    return sentence(
      typeof reply.message === "string" && reply.message
        ? reply.message
        : "The game didn't take it",
    );
  }

  function aimMonster(everywhere: boolean): {
    readonly name: string;
    readonly ids: readonly { readonly id: number; readonly cell: string }[];
  } | null {
    const name = form.monster;
    const at = monsterGroups.get(name);
    if (!name || !at) return { name: "", ids: [] };
    const ids = everywhere ? at.all : at.here;
    if (ids.length > 0) return { name, ids };
    const cell = at.all[0]?.cell ?? "";
    tell(
      "fight",
      `${name} isn't in this cell. ${canStartAuto ? "Auto Hunt goes to it." : `It's in ${cell}: jump there first.`}`,
    );
    return null;
  }

  function actHouse() {
    void press(bot.id, "goto", HOUSE.route, () => "Going to house.");
  }

  function actRest() {
    void press(bot.id, "goto", "/player/rest", () => "Resting.");
  }

  function actAttack() {
    const to = aimMonster(false);
    if (!to) return;
    const suffix =
      to.ids.length > 0 ? `?maps=${to.ids.map((m) => m.id).join(",")}` : "";
    void press(bot.id, "fight", `/combat/attack${suffix}`, (reply) => {
      if (reply.attacked !== true) return missedReply(reply);
      const target = isRecord(reply.target) ? reply.target : null;
      const got = String(target?.name ?? "");
      return to.name && got && !sameText(got, to.name)
        ? `Attacking ${got} instead of ${to.name}.`
        : `Attacking ${got || "a monster"}.`;
    });
  }

  function actStartAuto(command: CommandDef, everywhere: boolean) {
    const to = aimMonster(everywhere);
    if (!to) return;
    const suffix =
      to.ids.length > 0 ? `?maps=${to.ids.map((m) => m.id).join(",")}` : "";
    void press(
      bot.id,
      "fight",
      `${command.route}${suffix}`,
      () => `${command.label} started${to.name ? ` on ${to.name}` : ""}.`,
    );
  }

  function actStopAuto() {
    void press(bot.id, "fight", AUTO_STOP.route, () => "");
  }

  function actCancelTarget() {
    void press(bot.id, "fight", "/combat/cancel-target", (reply) => {
      const target = isRecord(reply.target) ? reply.target : null;
      return target?.name
        ? `Targeted ${String(target.name)} again.`
        : "Target cleared.";
    });
  }

  function actLeaveCombat() {
    void press(bot.id, "fight", "/combat/exit", (reply) =>
      reply.inCombat === true ? "Still in combat." : "Left combat.",
    );
  }

  function useSkill(slot: number) {
    if (commands.sentAt(bot.id, "/skills/use", `skill ${slot}`) != null) return;
    void press(
      bot.id,
      "skills",
      `/skills/use?index=${slot}`,
      (reply) =>
        reply.used === true
          ? `Pressed ${typeof reply.name === "string" && reply.name ? reply.name : `skill ${slot}`}.`
          : missedReply(reply),
      { as: `skill ${slot}` },
    );
  }

  // Game Options ---------------------------------------------------------------------------------
  const optAs = (name: string) => `option ${name}`;

  function currentOpt(name: string): unknown {
    return sending.has(name) ? sending.get(name) : optionsRead.value?.[name];
  }

  function toggleMore() {
    moreOpen = !moreOpen;
    savedMoreOpen = moreOpen;
  }

  async function setOption(
    name: string,
    value: boolean | number,
    note = "",
  ): Promise<void> {
    if (sending.has(name) || !isRecord(optionsRead.value)) return;
    const mine = sessionId;
    const id = bot.id;
    sending.set(name, value);
    // Discard any in-flight options GET started before this write.
    abortSlot("options");
    optionsRead = {
      ...optionsRead,
      asking: null,
      turn: optionsRead.turn + 1,
    };

    const reply = await press(id, name, "/game/options", () => note, {
      payload: { [name]: value },
      as: optAs(name),
    });

    if (mounted && mine === sessionId) {
      sending.delete(name);
      typed.delete(name);
      if (isRecord(reply) && isRecord(optionsRead.value)) {
        if (Object.hasOwn(reply, name)) {
          optionsRead = {
            ...optionsRead,
            value: { ...optionsRead.value, [name]: reply[name] },
          };
        } else {
          invalidateSlot("options");
        }
      }
    } else if (mounted && activeBotId === id) {
      // User switched away and back to the same bot while this write was in flight.
      invalidateSlot("options");
    }
  }

  function handleSwitchChange(name: string, event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    if (sending.has(name)) {
      input.checked = currentOpt(name) === true;
      return;
    }
    void setOption(name, input.checked);
  }

  function handleNumberInput(name: string, event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    typed.set(name, input.value);
  }

  function cancelNumber(name: string, input?: HTMLInputElement) {
    typed.delete(name);
    if (input) {
      input.value = String(currentOpt(name) ?? "");
    }
  }

  function commitNumber(spec: NumberOptionSpec, input: HTMLInputElement) {
    if (sending.has(spec.name)) return;
    const parsed = parseNumberOption(spec, input.value);
    if (!parsed.ok) {
      cancelNumber(spec.name, input);
      tell(spec.name, parsed.error, true);
      return;
    }
    typed.delete(spec.name);
    input.value = String(parsed.value);
    if (parsed.value !== currentOpt(spec.name)) {
      void setOption(spec.name, parsed.value, parsed.note);
    } else if (parsed.note) {
      tell(spec.name, parsed.note);
    }
  }

  function handleNumberKeydown(
    spec: NumberOptionSpec,
    event: KeyboardEvent,
  ) {
    const input = event.currentTarget as HTMLInputElement;
    if (event.key === "Escape") {
      event.preventDefault();
      cancelNumber(spec.name, input);
      input.blur();
    } else if (event.key === "Enter") {
      event.preventDefault();
      commitNumber(spec, input);
    }
  }

  // Raw packet sender ----------------------------------------------------------------------------
  let rawKindsForTarget = $derived(RAW_KINDS[raw.target]);
  let rawPlaceholder = $derived(
    raw.target === "client" && raw.kind === "json"
      ? '{"t":"xt","b":{"r":-1,"o":{}}}'
      : "%xt%zm%...%",
  );
  let rawSent = $derived(commands.sentAt(bot.id, "/packet/send"));
  let rawSlow = $derived(
    rawSent != null && monitor.nowPerf - rawSent > SLOW_MS,
  );

  function toggleRawPacket() {
    rawOpen = !rawOpen;
    savedRawOpen = rawOpen;
  }

  function setRawTarget(target: RawPacketTarget) {
    if (raw.target === target) return;
    raw.target = target;
    raw.kind = RAW_KINDS[target][0][0];
  }

  function pickRawHistory(item: RawPacketHistoryItem) {
    raw = { target: item.target, kind: item.kind, packet: item.packet };
    rawOpen = true;
    savedRawOpen = true;
    rawPacketEl?.focus();
  }

  function clearRawHistory() {
    rawHistory = [];
    savedRawHistory = rawHistory;
    savePacketHistory(rawHistory);
  }

  async function submitRawPacket(event: SubmitEvent) {
    event.preventDefault();
    if (commands.sentAt(bot.id, "/packet/send") != null) return;
    const { target, kind, packet } = raw;
    if (!packet.trim()) {
      tell("rawPacket", "Enter a packet first.", true);
      rawPacketEl?.focus();
      return;
    }
    const mine = sessionId;
    const reply = await press(
      bot.id,
      "rawPacket",
      "/packet/send",
      () => `Sent to ${target} (${kind}).`,
      { payload: { packet, target, kind } },
    );
    if (reply?.sent) {
      rawHistory = recordPacketHistory(rawHistory, { target, kind, packet });
      savedRawHistory = rawHistory;
      savePacketHistory(rawHistory);
      if (mounted && mine === sessionId && raw.packet === packet) {
        raw.packet = "";
      }
    }
  }

  // Read-only options summary rows ---------------------------------------------------------------
  let readOnlyOptionRows = $derived.by(() => {
    if (!canGameOptions || !optionsRead.value) return [];
    const read = optionsRead.value;
    const switches = [...DAILY_SWITCHES, ...MORE_SWITCHES].map((o) => [
      o.label,
      read[o.name] === true ? "On" : "Off",
    ]);
    const numbers = NUMBER_OPTIONS.map((o) => [
      o.label,
      String(read[o.name] ?? ""),
    ]);
    return [...switches, ...numbers];
  });
</script>

{#snippet renderSaid(place: string)}
  <p
    class={`said${liveSaid(place)?.bad ? " bad" : ""}`}
    role="status"
    data-key={`said ${place}`}
  >
    {#if liveSaid(place)}
      {#each liveSaid(place)!.fragments as frag, idx (idx)}
        {#if frag.kind === "map"}
          <MapName map={frag.map} />
        {:else if frag.kind === "boldPriv"}
          <b class="priv">{frag.text}</b>
        {:else}
          {frag.text}
        {/if}
      {/each}
    {/if}
  </p>
{/snippet}

{#snippet renderProblem(what: string, name: "map" | "bar" | "options", problem: string)}
  {#if problem}
    <p class="said bad" role="status">
      Couldn't read {what}: {sentence(problem)}{" "}
      <button
        type="button"
        class="link"
        data-again={name}
        onclick={() => invalidateSlot(name)}
      >
        Try again
      </button>
    </p>
  {/if}
{/snippet}

{#snippet actButton(
  actName: string,
  label: string,
  route: string,
  onclick: () => void,
  opts: { look?: "" | "dan"; key?: string } = {},
)}
  <button
    type="button"
    class={`btn ${opts.look ?? ""}${
      commands.sentAt(bot.id, route) != null &&
      monitor.nowPerf - commands.sentAt(bot.id, route)! > SLOW_MS
        ? " slow"
        : ""
    }`.trim()}
    data-key={opts.key ?? route}
    data-act={actName}
    aria-busy={commands.sentAt(bot.id, route) != null ? "true" : undefined}
    onclick={() => {
      if (commands.sentAt(bot.id, route) == null) onclick();
    }}
  >
    <span>
      {commands.sentAt(bot.id, route) != null &&
      monitor.nowPerf - commands.sentAt(bot.id, route)! > SLOW_MS
        ? `Waiting for ${machineOf(bot)}`
        : label}
    </span>
  </button>
{/snippet}

{#snippet switchOpt(name: string, label: string, about?: string)}
  <div class="opt" data-key={name}>
    <label for={`game-${name}`}>
      {label}{#if about}<small>{about}</small>{/if}
    </label>
    <i class="spin" hidden={!sending.has(name)}></i>
    <input
      type="checkbox"
      role="switch"
      class="switch"
      id={`game-${name}`}
      data-game={name}
      checked={currentOpt(name) === true}
      aria-busy={sending.has(name) ? "true" : undefined}
      onchange={(e) => handleSwitchChange(name, e)}
    />
    {#if isSlowGroup([["/game/options", optAs(name)]])}
      <p class="said" role="status">Waiting for {machineOf(bot)}</p>
    {:else}
      {@render renderSaid(name)}
    {/if}
  </div>
{/snippet}

{#snippet numberOpt(spec: NumberOptionSpec)}
  <div class="opt" data-key={spec.name}>
    <label for={`game-${spec.name}`}>
      {spec.label}<small id={`game-${spec.name}-about`}>{spec.description}</small>
    </label>
    <i class="spin" hidden={!sending.has(spec.name)}></i>
    <input
      type="text"
      inputmode="numeric"
      id={`game-${spec.name}`}
      data-number={spec.name}
      value={typed.get(spec.name) ?? String(currentOpt(spec.name) ?? "")}
      aria-describedby={`game-${spec.name}-about`}
      autocomplete="off"
      maxlength="6"
      readonly={sending.has(spec.name)}
      aria-busy={sending.has(spec.name) ? "true" : undefined}
      oninput={(e) => handleNumberInput(spec.name, e)}
      onchange={(e) => commitNumber(spec, e.currentTarget)}
      onkeydown={(e) => handleNumberKeydown(spec, e)}
    />
    {#if isSlowGroup([["/game/options", optAs(spec.name)]])}
      <p class="said" role="status">Waiting for {machineOf(bot)}</p>
    {:else}
      {@render renderSaid(spec.name)}
    {/if}
  </div>
{/snippet}

{#if !bot.online}
  {#if whyReadOnly}
    <p class="aside">{whyReadOnly}</p>
  {/if}
  <p class="quiet">
    This bot is offline. Controls will be available once it's running again.
  </p>
{:else if whyReadOnly}
  <p class="aside">{whyReadOnly}</p>
  {#if isDrawn && snap}
    <section>
      <h3>Location</h3>
      <p><MapName map={snap.map} />, {snap.cell}, {snap.pad}</p>
    </section>
    <section>
      <div class="title">
        <h3>Fight</h3>
        {#if canFight}
          <span class="quiet">{snap.inCombat ? "In combat" : "Not in combat"}</span>
        {/if}
      </div>
      {#if snap.target}
        <div class="meter">
          <p>
            <span>{snap.target.name}</span>
            <span><b>{fmt(snap.target.hp)}</b> / {fmt(snap.target.maxHp)}</span>
          </p>
          <Bar share={snap.target.hp / snap.target.maxHp} kind="bad" />
        </div>
      {:else}
        <p class="quiet">No target.</p>
      {/if}
    </section>
    {#if readOnlyOptionRows.length > 0}
      <section>
        <h3>Game options</h3>
        <dl class="opts">
          {#each readOnlyOptionRows as [k, v] (k)}
            <div><dt>{k}</dt><dd>{v}</dd></div>
          {/each}
        </dl>
      </section>
    {/if}
  {/if}
{:else if snap?.state === "loggedOut"}
  <section>
    <h3>Logged out</h3>
    <p class="quiet">Log in to move it, fight or start its script.</p>
    <CommandButton {bot} command={LOGIN} />
  </section>
{:else if !isDrawn || !snap}
  <p class="quiet">The game isn't loaded yet.</p>
{:else}
  {#if scriptRuns(bot)}
    <p class="aside warn" data-key="scriptGuard">
      <span>
        <strong>{snap.script.name ?? "A script"}</strong> is running — manual controls
        may conflict with it.
      </span>{" "}
      <CommandButton {bot} command={STOP} />
    </p>
  {/if}
  {#if snap.manualHold}
    <p class="aside" data-key="manualHold">
      <span>
        Manual hold is active — external drivers won't start jobs on this bot.
      </span>{" "}
      <CommandButton {bot} command={MANUAL_RELEASE} filled={false} />
    </p>
  {/if}

  {#if canGoto}
    <section data-key="move">
      <h3>Move</h3>
      <form id="move" class="fields" novalidate onsubmit={(e) => void submitMove(e)}>
        <label class="wide">
          Map
          <input
            type="text"
            class="priv"
            data-form="map"
            value={form.map}
            placeholder={roomless(snap.map) || "battleon"}
            autocomplete="off"
            autocapitalize="none"
            spellcheck="false"
            maxlength="64"
            oninput={handleMapInput}
          />
        </label>
        {#if jumping}
          <label class="pick" data-key="cells">
            Cell
            <select
              bind:this={moveCellEl}
              data-form="cell"
              value={chosenCell}
              onchange={(e) => handleCellEdit(e.currentTarget.value)}
            >
              <option value="">
                {!mapRead.value && !mapRead.problem ? "Loading…" : "Choose"}
              </option>
              {#each mapCells as c (c)}
                <option value={c}>
                  {c}{sameText(c, snap.cell) ? " (here)" : ""}
                </option>
              {/each}
            </select>
          </label>
        {:else}
          <label class="pick" data-key="cell">
            Cell
            <input
              bind:this={moveCellEl}
              type="text"
              data-form="cell"
              value={form.cell}
              placeholder="Enter"
              autocomplete="off"
              autocapitalize="none"
              spellcheck="false"
              maxlength="64"
              oninput={(e) => handleCellEdit(e.currentTarget.value)}
            />
          </label>
        {/if}
        <label class="pick">
          Pad
          <select
            data-form="pad"
            value={padValue}
            onchange={(e) => (form.pad = e.currentTarget.value)}
          >
            {#each PADS as p (p)}
              <option value={p}>{p}</option>
            {/each}
          </select>
        </label>
        <button
          type="submit"
          class={`btn${moveBtnSlow ? " slow" : ""}`}
          data-key={moveBtnRoute}
          aria-busy={moveBtnSent != null ? "true" : undefined}
        >
          <Icon name="pin" />
          <span>{moveBtnSlow ? `Waiting for ${machineOf(bot)}` : moveBtnLabel}</span>
        </button>
      </form>
      {@render renderSaid("move")}
      {#if !liveSaid("move")}
        <p class="quiet">
          {#if !jumping}
            Add a room number to join a specific room, e.g. battleon-1234.
          {:else if /-\d+$/.test(form.map.trim()) && !sameText(form.map, snap.map)}
            Already in this map. Join a different map first to switch rooms.
          {:else}
            Currently in <b><MapName map={snap.map} /></b> ({snap.cell}, {snap.pad}).
            Enter another map name to join it.
          {/if}
        </p>
      {/if}
      {@render renderProblem("this map", "map", mapRead.problem)}

      <form id="goto" class="fields" novalidate onsubmit={submitGoto}>
        <label class="wide">
          Player
          <input
            bind:this={gotoPlayerEl}
            type="text"
            class="priv"
            data-form="player"
            bind:value={form.player}
            placeholder="Go to player"
            autocomplete="off"
            autocapitalize="none"
            spellcheck="false"
            maxlength="64"
          />
        </label>
        <button
          type="submit"
          class={`btn${gotoSlow ? " slow" : ""}`}
          data-key="/player/goto"
          aria-busy={gotoSent != null ? "true" : undefined}
        >
          <span>{gotoSlow ? `Waiting for ${machineOf(bot)}` : "Go"}</span>
        </button>
        {@render actButton("house", HOUSE.label, HOUSE.route, actHouse)}
        {@render actButton("rest", "Rest", "/player/rest", actRest)}
      </form>
      {@render renderSaid("goto")}
    </section>
  {:else if canMove}
    <section>
      <h3>Move</h3>
      <form id="join" class="fields" onsubmit={(e) => void submitOlderJoin(e)}>
        <label class="wide">
          Map
          <input
            bind:this={olderMapEl}
            type="text"
            name="map"
            class="priv"
            bind:value={olderJoin.map}
            placeholder={roomless(snap.map) || "battleon"}
            autocomplete="off"
            autocapitalize="none"
            spellcheck="false"
            required
          />
        </label>
        <label class="pick">
          Cell
          <input
            type="text"
            name="cell"
            bind:value={olderJoin.cell}
            placeholder="Enter"
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <label class="pick">
          Pad
          <input
            type="text"
            name="pad"
            bind:value={olderJoin.pad}
            placeholder="Spawn"
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <button
          type="submit"
          class={`btn${olderJoinSlow ? " slow" : ""}`}
          data-key="/map/join"
          aria-busy={olderJoinSent != null ? "true" : undefined}
        >
          <Icon name="pin" />
          <span>{olderJoinSlow ? `Waiting for ${machineOf(bot)}` : "Join"}</span>
        </button>
      </form>
      <p class="quiet">
        Currently in <b><MapName map={snap.map} /></b> ({snap.cell}). Add a room
        number to pick a room, e.g. battleon-1234.
      </p>
      <CommandButton {bot} command={HOUSE} />
    </section>
  {/if}

  {#if canFight}
    <section data-key="fight">
      <div class="title">
        <h3>Fight</h3>
        <span class="quiet">{snap.inCombat ? "In combat" : "Not in combat"}</span>
      </div>
      {#if snap.target}
        <div class="meter">
          <p>
            <span>{snap.target.name}</span>
            <span><b>{fmt(snap.target.hp)}</b> / {fmt(snap.target.maxHp)}</span>
          </p>
          <Bar share={snap.target.hp / snap.target.maxHp} kind="bad" />
        </div>
      {:else}
        <p class="quiet">No target.</p>
      {/if}

      <div class="fields fight">
        <label class="wide">
          <span class="sr">Monster</span>
          <select
            data-form="monster"
            value={chosenMonster}
            onchange={(e) => (form.monster = e.currentTarget.value)}
          >
            <option value="">Any monster here</option>
            {#if monstersHere.length > 0}
              <optgroup label="In this cell">
                {#each monstersHere as [name] (name)}
                  <option value={name}>{name}</option>
                {/each}
              </optgroup>
            {/if}
            {#if monstersElsewhere.length > 0}
              <optgroup label="Elsewhere on this map">
                {#each monstersElsewhere as [name] (name)}
                  <option value={name}>{name}</option>
                {/each}
              </optgroup>
            {/if}
          </select>
        </label>
        {@render actButton("attack", "Attack", "/combat/attack", actAttack)}
        {#if snap.auto}
          {@render actButton(
            "auto-stop",
            `Stop ${snap.auto}`,
            AUTO_STOP.route,
            actStopAuto,
            {
              look: "dan",
              key: snap.auto === HUNT.label ? HUNT.route : AUTO.route,
            },
          )}
        {:else if canStartAuto}
          {@render actButton("auto", AUTO.label, AUTO.route, () =>
            actStartAuto(AUTO, false),
          )}
          {@render actButton("hunt", HUNT.label, HUNT.route, () =>
            actStartAuto(HUNT, true),
          )}
        {/if}
      </div>

      <div class="acts">
        {@render actButton(
          "cancel",
          "Cancel target",
          "/combat/cancel-target",
          actCancelTarget,
        )}
        {@render actButton("exit", "Leave combat", "/combat/exit", actLeaveCombat)}
      </div>

      {@render renderSaid("fight")}
      {#if scriptRuns(bot)}
        <p class="quiet">
          A script is handling combat. Stop it to use Auto Attack or Auto Hunt.
        </p>
      {/if}

      {#if barRead.problem}
        {@render renderProblem("the skills", "bar", barRead.problem)}
      {:else}
        <div class="skills" role="group" aria-label="Skills">
          {#each skillSlots as s (s.slot)}
            <button
              type="button"
              class="btn skill"
              data-key={s.slot}
              data-skill={s.slot}
              disabled={s.empty}
              aria-busy={commands.sentAt(
                bot.id,
                "/skills/use",
                `skill ${s.slot}`,
              ) != null
                ? "true"
                : undefined}
              aria-label={!barRead.value
                ? `Skill ${s.slot}, being read`
                : undefined}
              onclick={() => useSkill(s.slot)}
            >
              <b>{s.slot}</b>
              <span>{!barRead.value ? "" : s.empty ? "Empty" : s.name}</span>
            </button>
          {/each}
        </div>
        {#if skillsSlow}
          <p class="said" role="status">Waiting for {machineOf(bot)}</p>
        {:else}
          {@render renderSaid("skills")}
        {/if}
      {/if}
    </section>
  {:else if canAuto}
    <section>
      <div class="title"><h3>Fight</h3></div>
      {#if snap.target}
        <div class="meter">
          <p>
            <span>{snap.target.name}</span>
            <span><b>{fmt(snap.target.hp)}</b> / {fmt(snap.target.maxHp)}</span>
          </p>
          <Bar share={snap.target.hp / snap.target.maxHp} kind="bad" />
        </div>
      {:else}
        <p class="quiet">No target.</p>
      {/if}
      {#if snap.auto}
        <CommandButton
          {bot}
          command={{ ...AUTO_STOP, label: `Stop ${snap.auto}` }}
        />
      {:else if canStartAuto}
        <CommandButton {bot} command={AUTO} />
      {:else if scriptRuns(bot)}
        <p class="quiet">
          A script is handling combat. Stop it to use Auto Attack.
        </p>
      {/if}
    </section>
  {/if}

  {#if canGameOptions}
    <section data-key="game">
      <h3>Game options</h3>
      {#if !optionsRead.value}
        {#if optionsRead.problem}
          {@render renderProblem("the options", "options", optionsRead.problem)}
        {:else}
          <div
            class="waiting"
            role="status"
            aria-label="Reading the game options"
          >
            <i></i><i></i>
          </div>
        {/if}
      {:else}
        {@render renderProblem("them again", "options", optionsRead.problem)}
        <div class="opts">
          {#each DAILY_SWITCHES as opt (opt.name)}
            {@render switchOpt(opt.name, opt.label)}
          {/each}
          <button
            type="button"
            class="opt more-options"
            data-key="more"
            data-do="more-options"
            aria-expanded={moreOpen}
            aria-controls="moreOptions"
            onclick={toggleMore}
          >
            <span>{MORE_SWITCHES.length + NUMBER_OPTIONS.length} more options</span>
            <Icon name="down" />
          </button>
        </div>
        <div class="opts" id="moreOptions" hidden={!moreOpen}>
          {#each MORE_SWITCHES as opt (opt.name)}
            {@render switchOpt(opt.name, opt.label, opt.description)}
          {/each}
          {#each NUMBER_OPTIONS as spec (spec.name)}
            {@render numberOpt(spec)}
          {/each}
        </div>
        <p class="quiet">
          Changes apply until Turu closes. Save them in Options › Game to keep
          them permanently.
        </p>
      {/if}
    </section>
  {/if}

  <section data-key="account">
    <h3>Account</h3>
    <div class="acts">
      <CommandButton {bot} command={RELOGIN} />
      <CommandButton {bot} command={LOGOUT} />
    </div>
  </section>

  {#if allowRaw}
    <section class="raw-packet" data-key="raw-packet">
      <button
        type="button"
        class="opt raw-packet-toggle"
        data-do="raw-packet"
        aria-expanded={rawOpen}
        aria-controls="rawPacketBody"
        onclick={toggleRawPacket}
      >
        <span>Raw packet</span>
        <Icon name="down" />
      </button>
      <div id="rawPacketBody" class="raw-body" hidden={!rawOpen}>
        <p class="quiet">
          Sends a packet directly to the server or client. Malformed packets can
          disconnect the account.
        </p>
        <form
          id="rawPacket"
          class="raw-form"
          novalidate
          onsubmit={(e) => void submitRawPacket(e)}
        >
          <div class="raw-row">
            <div class="seg" role="group" aria-label="Packet destination">
              <button
                type="button"
                data-raw-target="server"
                aria-pressed={raw.target === "server"}
                onclick={() => setRawTarget("server")}
              >
                To server
              </button>
              <button
                type="button"
                data-raw-target="client"
                aria-pressed={raw.target === "client"}
                onclick={() => setRawTarget("client")}
              >
                To client
              </button>
            </div>
            <label class="raw-kind">
              <span>Format</span>
              <select
                data-raw="kind"
                bind:value={raw.kind}
              >
                {#each rawKindsForTarget as [value, label] (value)}
                  <option {value}>{label}</option>
                {/each}
              </select>
            </label>
          </div>
          <div class="raw-send">
            <label class="raw-input">
              <span class="sr">Packet</span>
              <input
                bind:this={rawPacketEl}
                type="text"
                class="mono priv"
                data-raw="packet"
                bind:value={raw.packet}
                placeholder={rawPlaceholder}
                maxlength="16384"
                autocomplete="off"
                autocapitalize="none"
                spellcheck="false"
                required
              />
            </label>
            <button
              type="submit"
              class={`btn pri${rawSlow ? " slow" : ""}`}
              data-key="/packet/send"
              aria-busy={rawSent != null ? "true" : undefined}
            >
              <Icon name="send" />
              <span>{rawSlow ? `Waiting for ${machineOf(bot)}` : "Send"}</span>
            </button>
          </div>
        </form>
        {@render renderSaid("rawPacket")}
        {#if rawHistory.length > 0}
          <div class="raw-hist">
            <div class="raw-hist-head">
              <span>Recent packets</span>
              <button
                type="button"
                class="link"
                data-do="raw-clear"
                onclick={clearRawHistory}
              >
                Clear
              </button>
            </div>
            <ul>
              {#each rawHistory as item, i (`${i}:${item.target}:${item.kind}:${item.packet}`)}
                <li>
                  <button
                    type="button"
                    data-raw-pick={i}
                    onclick={() => pickRawHistory(item)}
                  >
                    <span class="raw-tag">{item.target} · {item.kind}</span>
                    <code class="priv">{item.packet}</code>
                  </button>
                </li>
              {/each}
            </ul>
          </div>
        {/if}
      </div>
    </section>
  {/if}
{/if}
