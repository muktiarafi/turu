// What's new since the page last looked, and whether someone wants to be told.
// Pure TypeScript with no DOM or browser globals so Vitest runs it directly in Node.

import type {
  BotEvent,
  BotNewsSource,
  MachineTrouble,
  MonitorNewsState,
} from "./types";

export type NotificationKind =
  | "script"
  | "gains"
  | "connection"
  | "death"
  | "drops"
  | "machine";

export type DropsPreference = "off" | "list" | "all";

export interface TellPreferences {
  script: boolean;
  gains: boolean;
  connection: boolean;
  death: boolean;
  drops: DropsPreference;
  machine: boolean;
}

export interface BotNotificationPref {
  name: string;
  muted: boolean;
  own: TellPreferences | null;
}

export interface NotificationPrefs {
  on: boolean;
  tell: TellPreferences;
  items: string;
  bots: Record<string, BotNotificationPref>;
}

export interface BotNewsItem {
  readonly kind: Exclude<NotificationKind, "machine">;
  readonly event: string;
  readonly text: string;
  readonly at: number;
  readonly seq: number;
}

export interface MachineNewsItem {
  readonly kind: "machine";
  readonly event: string;
  readonly text: string;
  readonly who: string;
  readonly secret: boolean;
  readonly host: string;
  readonly id: string;
  readonly at: number;
  readonly seq: -1;
}

export type NewsItem = BotNewsItem | MachineNewsItem;

export type NewsBatch =
  | { readonly bot: BotNewsSource; readonly items: BotNewsItem[] }
  | { readonly bot: null; readonly items: [MachineNewsItem] };

export interface ScanOptions {
  readonly machines?: readonly MachineTrouble[];
  readonly late?: (bot: BotNewsSource) => boolean;
}

export interface NotificationSupportInput {
  readonly secure: boolean;
  readonly api: boolean;
  readonly permission: string;
  readonly apple: boolean;
  readonly standalone: boolean;
  readonly port?: string | number;
}

export interface NotificationSupportResult {
  readonly can: boolean;
  readonly why: string;
  readonly command?: string;
}

/** What to be told about: [id, label, what it means]. Machines aren't a bot's, so no bot overrides them. */
export const KINDS: readonly (readonly [NotificationKind, string, string])[] = [
  [
    "script",
    "Script stopped or failed",
    "Excludes scripts you stop manually from this page",
  ],
  [
    "gains",
    "No gains",
    "Script is running but hasn't gained anything for 20 minutes",
  ],
  [
    "connection",
    "Disconnected or logged out",
    "Includes frozen game or unresponsive Turu client",
  ],
  ["death", "Character died", ""],
  ["drops", "Item dropped", ""],
  [
    "machine",
    "Machine health warning",
    "Low memory, container limit, or sustained high CPU",
  ],
];

export const DROPS: readonly (readonly [DropsPreference, string])[] = [
  ["off", "Never"],
  ["list", "Matching items"],
  ["all", "All drops"],
];

/** The kind each event of a bot is (bot/src/monitor/mod.rs, `EventKind`); the others are no news. */
const OF_EVENT: Record<string, Exclude<NotificationKind, "machine">> = {
  scriptStopped: "script",
  scriptError: "script",
  death: "death",
  connectionLost: "connection",
  relogin: "connection",
  logout: "connection",
  drop: "drops",
};

// What's wanted ----------------------------------------------------------------------------------

const USUAL: TellPreferences = {
  script: true,
  gains: true,
  connection: true,
  death: false,
  drops: "off",
  machine: true,
};

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function isDropsPreference(value: unknown): value is DropsPreference {
  return DROPS.some(([id]) => id === value);
}

function wants(from: unknown, usual: TellPreferences): TellPreferences {
  const src = asRecord(from);
  return {
    script: typeof src.script === "boolean" ? src.script : usual.script,
    gains: typeof src.gains === "boolean" ? src.gains : usual.gains,
    connection:
      typeof src.connection === "boolean" ? src.connection : usual.connection,
    death: typeof src.death === "boolean" ? src.death : usual.death,
    drops: isDropsPreference(src.drops) ? src.drops : usual.drops,
    machine: typeof src.machine === "boolean" ? src.machine : usual.machine,
  };
}

const keyOf = (name: string): string => String(name).toLowerCase();

/**
 * Normalizes persisted notification preferences. `bots` uses a null-prototype map so arbitrary
 * character names (`__proto__`, `constructor`, ...) cannot collide with `Object.prototype`.
 */
export function tidyPrefs(saved: unknown): NotificationPrefs {
  const from = asRecord(saved);
  const tell = wants(from.tell, USUAL);
  const bots: Record<string, BotNotificationPref> = Object.create(null);
  for (const [key, entry] of Object.entries(asRecord(from.bots))) {
    const { name, muted, own } = asRecord(entry);
    if (muted === true || own) {
      bots[keyOf(key)] = {
        name: String(name ?? key),
        muted: muted === true,
        own: own ? wants(own, tell) : null,
      };
    }
  }
  return {
    on: from.on === true,
    tell,
    items: typeof from.items === "string" ? from.items : "",
    bots,
  };
}

export function prefOf(
  prefs: NotificationPrefs,
  name: string,
): BotNotificationPref | null {
  const key = keyOf(name);
  return Object.hasOwn(prefs.bots, key) ? prefs.bots[key] : null;
}

/** Sets a bot's `{ muted, own }`; one with neither reverts to global defaults. */
export function setPref(
  prefs: NotificationPrefs,
  name: string,
  change: Partial<Pick<BotNotificationPref, "muted" | "own">>,
): void {
  const existing = prefOf(prefs, name);
  const next: BotNotificationPref = {
    muted: false,
    own: null,
    ...existing,
    name,
    ...change,
  };
  if (next.muted || next.own) {
    prefs.bots[keyOf(name)] = next;
  } else {
    delete prefs.bots[keyOf(name)];
  }
}

/** Whether an item matches the comma-separated watch list (substring match, like Turu's Drop List). */
export function listed(items: string, name: string): boolean {
  const needle = name.toLowerCase();
  return items
    .split(",")
    .map((s) => s.trim().toLowerCase())
    .some((s) => s.length > 0 && needle.includes(s));
}

/** Whether `item` of the bot called `name` (`null` for machine alerts) should notify. */
export function wanted(
  prefs: NotificationPrefs,
  name: string | null,
  item: { readonly kind: NotificationKind; readonly text: string },
): boolean {
  const bot = name == null ? null : prefOf(prefs, name);
  if (bot?.muted) return false;
  const active = bot?.own ?? prefs.tell;
  if (item.kind === "drops") {
    const mode = active.drops;
    return (
      mode === "all" ||
      (mode === "list" &&
        listed(prefs.items, item.text.replace(/ x\d+$/, "")))
    );
  }
  return active[item.kind] === true;
}

// What's new -------------------------------------------------------------------------------------

/** A bot that wasn't there before may have events from before it was seen. */
const JUST_NOW_MS = 30_000;
/** A lost connection is told once, not again as it relogs. */
const ONE_LOSS_MS = 60_000;
/** Machine trouble takes the machines' hours, which come after the first state. */
const SETTLING_MS = 20_000;
/** A game that answers does so every 2 s, or twice a minute while nobody watched. */
const FROZEN_MS = 15_000;
/** Looks come every second; a longer gap is a lost connection or a computer asleep. */
const GAP_MS = 5_000;
/** Trouble that was gone for less than this is the same trouble. */
const SAME_TROUBLE_MS = 10 * 60_000;

interface SeenBot {
  seq: number;
  at: number;
  known: Set<string>;
  stalled: number | null;
  late: number | null;
  loss: number;
  online: boolean;
}

/**
 * Tracks what was already seen for each bot and machine. `scan(state, at, { machines, late })`
 * returns only newly occurred items. `at` runs on the page's monotonic clock. What is already
 * present when the page opens is marked seen and never notified; reconnects never replay old news.
 */
export function watcher() {
  const seen = new Map<string, SeenBot>();
  const troubles = new Map<string, number>();
  let began: number | null = null;
  let last: number | null = null;
  let going = new Set<string>();

  function ofBot(
    bot: BotNewsSource,
    first: boolean,
    clock: number,
    late: boolean,
  ): BotNewsItem[] {
    const was = seen.get(bot.id);
    const events: readonly BotEvent[] = bot.recent ?? [];
    const newest = events[0];
    const is: SeenBot = {
      ...(was ?? {
        seq: -1,
        at: 0,
        known: new Set<string>(),
        stalled: null,
        late: null,
        loss: -Infinity,
      }),
      online: bot.online,
    };
    seen.set(bot.id, is);

    const keys = events.map((e) => `${e.seq} ${e.at}`);
    // Sequence numbers restart when the bot's Turu restarts while timestamps continue. Anything
    // already present in the previous scan is never new even if the system clock stepped back.
    const fresh = was
      ? events.filter(
          (e, i) => (e.seq > was.seq || e.at > was.at) && !was.known.has(keys[i]),
        )
      : first || !bot.online
        ? []
        : events.filter((e) => e.at > clock - JUST_NOW_MS);

    if (newest) {
      is.seq = newest.seq;
      is.at = Math.max(is.at, ...events.map((e) => e.at));
      is.known = new Set(keys);
    }

    const items: BotNewsItem[] = fresh.reverse().flatMap((e) =>
      Object.hasOwn(OF_EVENT, e.kind)
        ? [
            {
              kind: OF_EVENT[e.kind],
              event: e.kind,
              text: String(e.text ?? ""),
              at: e.at,
              seq: e.seq,
            },
          ]
        : [],
    );

    const edge = (
      kind: Exclude<NotificationKind, "machine">,
      text: string,
      key: number,
    ) => items.push({ kind, event: kind, text, at: key, seq: -1 });

    if (bot.stalledSince != null && bot.stalledSince !== is.stalled) {
      is.stalled = bot.stalledSince;
      if (was) {
        edge(
          "gains",
          "Its script runs, but gained nothing for 20 minutes",
          bot.stalledSince,
        );
      }
    }
    if (was?.online && !bot.online) {
      edge("connection", "Its Turu stopped answering", bot.lastSeen ?? clock);
    }

    // Notify once per freeze: `sampledAt` stops advancing while the game is frozen.
    const answered = bot.snapshot?.sampledAt;
    if (!was && answered != null && clock - answered > FROZEN_MS) {
      is.late = answered;
    }
    if (late && answered != null && answered !== is.late) {
      is.late = answered;
      if (was) {
        edge("connection", "The game hasn't answered for a while", answered);
      }
    }

    return items.filter((item) => {
      if (item.kind !== "connection") return true;
      const again = item.at - is.loss < ONE_LOSS_MS;
      is.loss = item.at;
      return !again;
    });
  }

  return {
    scan(
      state: MonitorNewsState,
      at: number,
      { machines = [], late = () => false }: ScanOptions = {},
    ): NewsBatch[] {
      const first = began == null;
      const news: NewsBatch[] = [];
      began ??= at;

      // Trouble present before a disconnect/sleep gap continued through it.
      if (last != null && at - last > GAP_MS) {
        for (const key of going) troubles.set(key, at);
      }
      last = at;
      going = new Set<string>();

      for (const bot of state.bots) {
        const items = ofBot(bot, first, state.now, late(bot));
        if (items.length > 0) {
          news.push({ bot, items });
        }
      }

      for (const trouble of machines) {
        const key = [trouble.host, trouble.about, trouble.id ?? ""].join(" ");
        const before = troubles.get(key);
        troubles.set(key, at);
        going.add(key);
        if (
          at - began > SETTLING_MS &&
          (before == null || at - before > SAME_TROUBLE_MS)
        ) {
          news.push({
            bot: null,
            items: [
              {
                kind: "machine",
                event: trouble.about,
                text: trouble.why,
                who: trouble.who,
                secret: trouble.secret === true,
                host: trouble.host,
                id: trouble.id ?? "",
                at: state.now,
                seq: -1,
              },
            ],
          });
        }
      }

      return news;
    },
  };
}

// What it says -----------------------------------------------------------------------------------

const LINES = 3;
const LONGEST = 160;
const cut = (text: string): string =>
  text.length > LONGEST ? `${text.slice(0, LONGEST - 1)}…` : text;

/** Generic labels used in streamer mode so character/room names in raw event text never leak. */
const PLAINLY: Record<string, string> = {
  scriptStopped: "Its script stopped",
  scriptError: "Its script failed",
  death: "Died",
  connectionLost: "Connection lost",
  relogin: "Disconnected, relogging",
  logout: "Logged out",
};

/** Formats one news item into a single notification line. */
export function lineOf(item: NewsItem, hidden: boolean): string {
  if (item.kind === "drops") return cut(`Dropped ${item.text}`);
  return cut(
    hidden && Object.hasOwn(PLAINLY, item.event)
      ? PLAINLY[item.event]
      : item.text,
  );
}

/**
 * Composes `{ title, body, tag }` for a non-empty list of news items for one bot or machine.
 * Identical news produces an identical `tag` so multiple open pages deduplicate it.
 */
export function compose(
  name: string | null,
  items: readonly NewsItem[],
  hidden: boolean,
): { readonly title: string; readonly body: string; readonly tag: string } {
  const last = items.at(-1);
  if (!last) {
    throw new Error("compose requires at least one news item");
  }
  const machine = last.kind === "machine";
  const title = machine
    ? hidden && last.secret
      ? "One of your bots"
      : last.who
    : hidden
      ? "One of your bots"
      : (name ?? "One of your bots");
  const lines = items.slice(0, LINES).map((item) => lineOf(item, hidden));
  if (items.length > LINES) {
    lines.push(`and ${items.length - LINES} more`);
  }
  const tag = machine
    ? [last.host, last.event, last.id, ""].join(" ")
    : [name ?? "", last.event, last.at, last.seq].join(" ");
  return { title, body: lines.join("\n"), tag };
}

/** Determines whether notifications can be enabled on this device and why if not. */
export function support({
  secure,
  api,
  permission,
  apple,
  standalone,
  port,
}: NotificationSupportInput): NotificationSupportResult {
  if (!secure) {
    return {
      can: false,
      why: "Browser notifications require HTTPS or localhost. On the computer running Turu, enable HTTPS with Tailscale Serve:",
      command: `tailscale serve --bg ${port || 80}`,
    };
  }
  if (apple && !standalone) {
    return {
      can: false,
      why: "On iPhone and iPad, notifications only work after adding this page to your Home Screen. Tap Share, then Add to Home Screen, and open it from there.",
    };
  }
  if (!api) {
    return { can: false, why: "This browser doesn't support notifications." };
  }
  if (permission === "denied") {
    return {
      can: false,
      why: "This browser blocks them for this page. Allow notifications in your browser's site settings, then reload.",
    };
  }
  return { can: true, why: "" };
}
