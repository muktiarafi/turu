// Pure domain predicates, bot status derivation, trouble detection, and command definitions.
// No DOM globals or raw HTML strings so Vitest tests run directly in Node.

import { FEATURES_BEFORE, type HubFeature } from "./contracts";
import { span } from "./format";
import type {
  BotEntry,
  BotSection,
  Capabilities,
  LinkState,
  MonitorState,
  StateTone,
} from "./types";

/** A tab whose game hasn't answered for this long isn't responding. */
export const STALE_MS = 15_000;

export interface TextFragment {
  readonly text: string;
  readonly priv?: boolean;
}

export interface CommandDef {
  readonly id?: string;
  readonly key?: string;
  readonly label: string;
  readonly route: string;
  readonly icon?: string;
  readonly look: "" | "pri" | "dan";
  readonly payload?: Record<string, unknown>;
  readonly asks?: "join" | "goto" | "loadout";
  readonly ask?: (bot: BotEntry) => readonly TextFragment[];
}

export interface BotTrouble {
  readonly kind: "bad" | "warn";
  readonly why: string;
  readonly open?: BotSection;
  readonly command?: CommandDef | null;
}

export interface PlaceLabel {
  readonly prefix: string;
  readonly privLabel: string;
}

export const SECTIONS: readonly (readonly [
  BotSection,
  string,
  HubFeature?,
])[] = [
  ["overview", "Overview"],
  ["control", "Control", "script"],
  ["vault", "Vault", "vault"],
  ["scripts", "Scripts", "scriptOptions"],
  ["chat", "Chat", "chat"],
  ["log", "Log"],
];

export function isSection(name: string | undefined): name is BotSection {
  return SECTIONS.some(([id]) => id === name);
}

export const nameOf = (b: Pick<BotEntry, "label" | "snapshot">): string =>
  b.snapshot?.name || b.label;

/** A map's name without its room: "battleon-1234" -> "battleon". */
export const roomless = (map: string | null | undefined): string =>
  String(map ?? "").replace(/-.*$/, "");

export const machineOf = (b: Pick<BotEntry, "machine">): string =>
  b.machine ?? "This PC";

export const perHour = (n: number, seconds: number): number | null =>
  seconds >= 60 ? Math.round((n * 3600) / seconds) : null;

export const goldPerHour = (b: BotEntry): number | null => {
  const s = b.online ? b.snapshot?.session : null;
  return s ? perHour(s.gold, s.seconds) : null;
};

export const inGame = (b: BotEntry): boolean =>
  b.online &&
  b.snapshot != null &&
  ["playing", "dead", "loading"].includes(b.snapshot.state);

export const paused = (b: BotEntry): boolean =>
  b.snapshot?.script.status === "[Paused]";

export const scriptRuns = (b: BotEntry): boolean =>
  Boolean(b.online && b.snapshot?.script.running);

/** Where a bot runs, structured so Army account labels blur in Streamer Mode without raw HTML. */
export function placeInfo(b: BotEntry): PlaceLabel {
  if (b.kind === "offline") return { prefix: "Last run", privLabel: "" };
  if (b.id.includes("army:")) {
    return b.label === nameOf(b)
      ? { prefix: "Army", privLabel: "" }
      : { prefix: "Army · ", privLabel: b.label };
  }
  return { prefix: b.label, privLabel: "" };
}

export function answersLate(
  b: BotEntry,
  state: Pick<MonitorState, "now"> | null,
  link: LinkState,
  connectedForMs: number,
): boolean {
  return (
    b.online &&
    b.kind === "tab" &&
    b.snapshot != null &&
    state != null &&
    link === "live" &&
    // While nobody watched, tabs were sampled twice a minute: give the first live read time to arrive.
    connectedForMs > STALE_MS &&
    state.now - b.snapshot.sampledAt > STALE_MS
  );
}

export function stalledFor(
  b: BotEntry,
  state: Pick<MonitorState, "now"> | null,
): number | null {
  return b.online && b.stalledSince != null && state != null
    ? state.now - b.stalledSince
    : null;
}

const STATES: Record<string, readonly [string, StateTone]> = {
  playing: ["Idle", "ok"],
  dead: ["Dead", "bad"],
  loading: ["Loading", "warn"],
  loggedOut: ["Logged out", "off"],
  notLoaded: ["Game not loaded", "off"],
};

export interface StatusContext {
  readonly state: Pick<MonitorState, "now"> | null;
  readonly link: LinkState;
  readonly connectedForMs: number;
  readonly isMuted: (b: BotEntry) => boolean;
}

/** `[label, "ok" | "warn" | "bad" | "off"]`. */
export function status(
  b: BotEntry,
  ctx: StatusContext,
): readonly [string, StateTone] {
  const s = b.snapshot;
  if (!b.online) return ["Offline", "off"];
  if (!s) return [b.kind === "army" ? "Starting" : "Waiting", "off"];
  if (answersLate(b, ctx.state, ctx.link, ctx.connectedForMs)) {
    return ["Not responding", "bad"];
  }
  if (s.relogging) return ["Relogging", "warn"];
  if (s.script.status === "[Error]") return ["Script error", "bad"];
  if (s.state === "playing") {
    if (s.script.running) {
      if (paused(b)) return ["Paused", "warn"];
      const quiet = stalledFor(b, ctx.state);
      return quiet != null && !ctx.isMuted(b)
        ? [`No gains ${span(quiet)}`, "warn"]
        : ["Running", "ok"];
    }
    if (s.auto) return [s.auto, "ok"];
    if (s.manualHold) return ["Manual hold", "warn"];
  }
  return STATES[s.state] ?? [String(s.state), "off"];
}

export function trouble(b: BotEntry, ctx: StatusContext): BotTrouble | null {
  if (!b.online || !b.snapshot || !ctx.state) return null;
  const s = b.snapshot;
  const script = s.script.name ?? "The script";
  if (answersLate(b, ctx.state, ctx.link, ctx.connectedForMs)) {
    return {
      kind: "bad",
      why: `No response for ${span(ctx.state.now - s.sampledAt)}. The game may be frozen.`,
    };
  }
  if (s.script.status === "[Error]") {
    return {
      kind: "bad",
      why: `${script} stopped with an error.`,
      open: "log",
      command:
        s.state === "playing" && s.script.name
          ? { ...START, label: "Restart" }
          : null,
    };
  }
  if (s.state === "loggedOut" && !s.relogging) {
    return {
      kind: "bad",
      why: "Logged out. Auto Relogin isn't reconnecting it.",
      command: LOGIN,
    };
  }
  if (status(b, ctx)[0].startsWith("No gains")) {
    const quiet = stalledFor(b, ctx.state) ?? 0;
    return {
      kind: "warn",
      why: `${script} is running, but hasn't gained anything for ${span(quiet)}.`,
      open: "log",
    };
  }
  return null;
}

// Commands --------------------------------------------------------------------------------------

export const START: CommandDef = {
  label: "Start",
  route: "/script/start",
  icon: "play",
  look: "pri",
};
export const LOAD: CommandDef = {
  label: "Load script",
  route: "/script/load",
  icon: "scripts",
  look: "",
};
export const RESUME: CommandDef = {
  label: "Resume",
  route: "/script/resume",
  icon: "play",
  look: "",
};
export const PAUSE: CommandDef = {
  label: "Pause",
  route: "/script/pause",
  icon: "pause",
  look: "",
};
export const STOP: CommandDef = {
  label: "Stop",
  route: "/script/stop",
  icon: "stop",
  look: "dan",
  ask: (b) => [
    { text: `Stop ${b.snapshot?.script.name ?? "the script"} on ` },
    { text: nameOf(b), priv: true },
    { text: "?" },
  ],
};
export const AUTO: CommandDef = {
  label: "Auto Attack",
  route: "/auto/attack",
  icon: "sword",
  look: "",
};
export const HUNT: CommandDef = {
  label: "Auto Hunt",
  route: "/auto/hunt",
  icon: "sword",
  look: "",
};
export const AUTO_STOP: CommandDef = {
  label: "Stop auto",
  route: "/auto/stop",
  icon: "stop",
  look: "dan",
};
export const HOUSE: CommandDef = {
  label: "House",
  route: "/map/house",
  icon: "house",
  look: "",
};
export const RELOGIN: CommandDef = {
  label: "Relogin",
  route: "/relogin",
  icon: "relog",
  look: "",
  ask: (b) => [
    { text: "Relog " },
    { text: nameOf(b), priv: true },
    { text: "? This logs the account out and back in." },
  ],
};
export const LOGOUT: CommandDef = {
  label: "Log out",
  route: "/logout",
  icon: "logout",
  look: "dan",
  ask: (b) => [
    { text: "Log out " },
    { text: nameOf(b), priv: true },
    { text: "? Auto Relogin won't reconnect it." },
  ],
};
export const LOGIN: CommandDef = {
  label: "Log in",
  route: "/login",
  icon: "login",
  look: "pri",
};
export const FORGET: CommandDef = {
  label: "Forget",
  route: "/forget",
  icon: "trash",
  look: "dan",
  ask: (b) => [
    { text: "Remove " },
    { text: nameOf(b), priv: true },
    { text: " from this list? Its saved events and history will also be cleared." },
  ],
};
export const FOCUS: CommandDef = {
  label: "Show on PC",
  route: "/focus",
  icon: "focus",
  look: "",
};
export const RESTART: CommandDef = {
  label: "Restart client",
  route: "/restart",
  icon: "relog",
  look: "",
  ask: (b) => [
    { text: "Restart " },
    { text: nameOf(b), priv: true },
    { text: "? The client will close and relaunch." },
  ],
};
export const CLOSE: CommandDef = {
  label: "Close",
  route: "/close",
  icon: "x",
  look: "dan",
  ask: (b) => [{ text: "Close " }, { text: nameOf(b), priv: true }, { text: "?" }],
};
export const MANUAL_HOLD: CommandDef = {
  label: "Manual hold",
  route: "/manual/hold",
  icon: "pause",
  look: "",
};
export const MANUAL_RELEASE: CommandDef = {
  label: "Release hold",
  route: "/manual/release",
  icon: "play",
  look: "pri",
};

export const JOIN: CommandDef = {
  label: "Join map",
  route: "/map/join",
  icon: "pin",
  look: "",
  asks: "join",
};
export const GOTO: CommandDef = {
  label: "Go to player",
  route: "/player/goto",
  icon: "person",
  look: "",
  asks: "goto",
};
export const EQUIP_SET: CommandDef = {
  label: "Equip loadout",
  route: "/loadout/equip",
  icon: "vault",
  look: "",
  asks: "loadout",
};

function optionCommand(
  label: string,
  name: string,
  value: boolean,
  icon: string,
): CommandDef {
  return {
    id: `${name} ${value}`,
    label,
    route: "/game/options",
    payload: { [name]: value },
    icon,
    look: "",
  };
}

export const HEADLESS: readonly [CommandDef, CommandDef] = [
  optionCommand("Headless Mode on", "headlessMode", true, "eyeoff"),
  optionCommand("Headless Mode off", "headlessMode", false, "eye"),
];

export const LAG_KILLER: readonly [CommandDef, CommandDef] = [
  optionCommand("Lag Killer on", "lagKiller", true, "eyeoff"),
  optionCommand("Lag Killer off", "lagKiller", false, "eye"),
];

export const COMMANDS_BY_ROUTE: Readonly<Record<string, CommandDef>> =
  Object.fromEntries(
    [
      START,
      RESUME,
      PAUSE,
      STOP,
      AUTO,
      AUTO_STOP,
      HOUSE,
      RELOGIN,
      LOGOUT,
      LOGIN,
      FORGET,
      FOCUS,
      RESTART,
      CLOSE,
      MANUAL_HOLD,
      MANUAL_RELEASE,
    ].map((c) => [c.route, c]),
  );

export const BULK_PRIMARY: readonly CommandDef[] = [START, LOAD, STOP];
export const BULK_MORE: readonly CommandDef[] = [
  RELOGIN,
  EQUIP_SET,
  JOIN,
  GOTO,
  AUTO,
  { ...AUTO_STOP, label: "Stop auto" },
  ...HEADLESS,
  ...LAG_KILLER,
  FORGET,
];

export const commandId = (command: CommandDef): string =>
  command.id ?? command.route;

export function findBulkCommand(id: string): CommandDef | undefined {
  return [...BULK_PRIMARY, ...BULK_MORE].find((c) => commandId(c) === id);
}

/** Whether a bot's machine advertises a feature (`bot/src/monitor/hub.rs::FEATURES`). */
export function can(
  b: BotEntry,
  feature: HubFeature,
  hostCaps: Capabilities | null | undefined,
): boolean {
  const list: readonly string[] = b.machine
    ? (b.capabilities?.features ?? FEATURES_BEFORE)
    : (hostCaps?.features ?? FEATURES_BEFORE);
  return list.includes(feature);
}

/** Why a bot cannot take commands from this page, or `null` when it can. */
export function readOnly(
  b: BotEntry,
  allowControl: boolean,
): string | null {
  if (!allowControl) {
    return "Read-only mode. Turn on Allow Control in Turu (Options › Application › Monitor & Control) to send commands.";
  }
  if (b.online && b.capabilities && !b.capabilities.commands) {
    return `${b.machine ?? "This machine"} is read-only. Turn on Accept Commands on that machine (Options › Application › Report to Another Monitor) to send commands.`;
  }
  return null;
}

/** Whether a command currently applies to `b`. */
export function appliesTo(
  route: string,
  b: BotEntry,
  hostCaps: Capabilities | null | undefined,
): boolean {
  switch (route) {
    case START.route:
      return (
        b.online &&
        Boolean(b.snapshot?.script.name) &&
        !b.snapshot?.script.running &&
        !b.snapshot?.auto
      );
    case LOAD.route:
      return b.online && b.snapshot != null && can(b, "scriptLoad", hostCaps);
    case STOP.route:
      return scriptRuns(b);
    case AUTO.route:
      return (
        b.online &&
        b.snapshot?.state === "playing" &&
        !b.snapshot.script.running &&
        !b.snapshot.auto
      );
    case AUTO_STOP.route:
      return b.online && Boolean(b.snapshot?.auto);
    case RELOGIN.route:
      return inGame(b);
    case JOIN.route:
      return inGame(b) && can(b, "move", hostCaps);
    case GOTO.route:
      return inGame(b) && can(b, "goto", hostCaps);
    case EQUIP_SET.route:
      return inGame(b) && can(b, "vault", hostCaps);
    case "/game/options":
      return b.online && b.snapshot != null && can(b, "gameOptions", hostCaps);
    case FORGET.route:
      return !b.online && b.kind !== "tab";
    default:
      return false;
  }
}

/** Primary action buttons shown in a bot's run strip. */
export function runCommands(
  b: BotEntry,
  hostCaps: Capabilities | null | undefined,
): CommandDef[] {
  if (!b.online) return appliesTo(FORGET.route, b, hostCaps) ? [FORGET] : [];
  if (scriptRuns(b)) return [paused(b) ? RESUME : PAUSE, STOP];
  if (b.snapshot?.auto) {
    return [{ ...AUTO_STOP, label: `Stop ${b.snapshot.auto}` }];
  }
  if (b.snapshot?.state === "loggedOut") return [LOGIN];
  return b.snapshot?.script.name ? [START] : [];
}

/** Sections available for `b`; offline bots show all so each section can show its offline note. */
export function sectionsOf(
  b: BotEntry | null | undefined,
  hostCaps: Capabilities | null | undefined,
): readonly (readonly [BotSection, string, HubFeature?])[] {
  return SECTIONS.filter(
    ([, , feature]) => !b?.online || !feature || can(b, feature, hostCaps),
  );
}

/** Event badge tone on charts and in event feeds. */
export const EVENT_KIND: Readonly<Record<string, StateTone>> = {
  drop: "ok",
  death: "bad",
  scriptError: "bad",
  connectionLost: "bad",
  relogin: "warn",
  logout: "warn",
  scriptOptions: "warn",
};
