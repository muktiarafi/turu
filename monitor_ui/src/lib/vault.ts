// Pure helpers for the Vault section & bulk Equip Loadout dialog:
// response sanitization, item filtering/sorting, enhancement labels, report formatting,
// read-invalidation keys, and cross-bot loadout aggregation.

import { botPath, getJson } from "./api";
import { isRecord } from "./control";
import { fmt, plural, span } from "./format";
import type {
  BankReadData,
  BotEntry,
  CommandReply,
  DropsReadData,
  LoadoutEntry,
  LoadoutsReadData,
  QuestEntry,
  QuestLookupResult,
  QuestNeed,
  QuestsReadData,
  Snapshot,
  VaultItem,
  VaultItemKind,
  VaultSortOrder,
  VaultTab,
} from "./types";

/** While a script farms, the stream shows a change every second: throttle repeated reads of one kind. */
export const READ_GAP_MS = 5000;

export type VaultReadName = "bag" | "bank" | "sets" | "drops" | "quests";

export const VAULT_READ_NAMES: readonly VaultReadName[] = [
  "bag",
  "bank",
  "sets",
  "drops",
  "quests",
];

export const VAULT_TAB_NEEDS: Readonly<Record<VaultTab, readonly VaultReadName[]>> = {
  bag: ["bag", "sets"],
  bank: ["bank"],
  drops: ["drops"],
  quests: ["quests"],
};

const WEARABLE_SLOTS = new Set([
  "weapon",
  "class",
  "armor",
  "helm",
  "cape",
  "pet",
]);

export const VAULT_KINDS: readonly (readonly [
  VaultItemKind,
  string,
  (item: VaultItem) => boolean,
])[] = [
  ["all", "All", () => true],
  ["weapon", "Weapons", (i) => i.slot === "weapon"],
  ["class", "Classes", (i) => i.slot === "class"],
  ["armor", "Armor", (i) => i.slot === "armor"],
  ["helm", "Helms", (i) => i.slot === "helm"],
  ["cape", "Capes", (i) => i.slot === "cape"],
  ["pet", "Pets", (i) => i.slot === "pet"],
  ["misc", "Misc", (i) => !WEARABLE_SLOTS.has(i.slot)],
  ["ac", "AC", (i) => i.ac],
  ["equipped", "Equipped", (i) => i.equipped],
];

const { compare } = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
});

export const byItemName = (
  a: Pick<VaultItem, "name">,
  b: Pick<VaultItem, "name">,
): number => compare(a.name, b.name);

export const VAULT_ORDERS: Readonly<
  Record<VaultSortOrder, readonly [string, (a: VaultItem, b: VaultItem) => number]>
> = {
  name: ["Name", byItemName],
  amount: ["Amount", (a, b) => b.quantity - a.quantity || byItemName(a, b)],
  level: ["Level", (a, b) => b.level - a.level || byItemName(a, b)],
  type: [
    "Type",
    (a, b) => compare(a.category, b.category) || byItemName(a, b),
  ],
};

export const LOADOUT_SOURCES: readonly (readonly [string, string])[] = [
  ["account", "Loadouts"],
  ["army", "Army"],
  ["cbo", "CoreBots"],
];

function objectList(value: unknown): Record<string, unknown>[] {
  return Array.isArray(value)
    ? value.filter(
        (v): v is Record<string, unknown> =>
          Boolean(v) && typeof v === "object" && !Array.isArray(v),
      )
    : [];
}

export function finiteNumber(value: unknown): number {
  const n = Number(value);
  return Number.isFinite(n) ? n : 0;
}

function parsePositiveId(value: unknown): number | null {
  if (typeof value === "number") {
    return Number.isSafeInteger(value) && value > 0 ? value : null;
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (!/^\d+$/.test(trimmed)) return null;
    const n = Number(trimmed);
    return Number.isSafeInteger(n) && n > 0 ? n : null;
  }
  return null;
}

export function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.map(String) : [];
}

/** Capitalizes the first character and ensures ending punctuation (matches `vault.js::sentence`). */
export function capSentence(text: unknown): string {
  const t = String(text ?? "").trim();
  if (!t) return "";
  return `${t.charAt(0).toUpperCase()}${t.slice(1)}`.replace(/[^.!?]$/, "$&.");
}

export function tidyItem(raw: Record<string, unknown>): VaultItem {
  return {
    id: finiteNumber(raw.id),
    name: String(raw.name ?? ""),
    category: String(raw.category ?? ""),
    slot: String(raw.slot ?? "").toLowerCase(),
    quantity: finiteNumber(raw.quantity),
    max: finiteNumber(raw.maxStack),
    level: finiteNumber(raw.enhancementLevel),
    enhancement: String(raw.enhancement ?? ""),
    equipped: raw.equipped === true,
    ac: raw.ac === true,
  };
}

function tidyUniqueItems(
  rawList: readonly Record<string, unknown>[],
  transform: (item: VaultItem) => VaultItem = (item) => item,
): VaultItem[] {
  const seen = new Set<number>();
  const out: VaultItem[] = [];
  for (const raw of rawList) {
    const id = parsePositiveId(raw.id);
    if (id == null || seen.has(id)) continue;
    seen.add(id);
    out.push(transform({ ...tidyItem(raw), id }));
  }
  return out;
}

export function tidyNeeds(value: unknown): QuestNeed[] {
  return objectList(value).map((r) => ({
    name: String(r.name ?? ""),
    quantity: finiteNumber(r.quantity),
    have: finiteNumber(r.have),
    temp: r.temp === true,
  }));
}

export function tidyQuest(raw: Record<string, unknown>): QuestEntry {
  const seenRewards = new Set<number>();
  const rewards: { id: number; name: string }[] = [];
  for (const r of objectList(raw.rewards)) {
    const id = parsePositiveId(r.id);
    const name = String(r.name ?? "");
    if (id == null || !name || seenRewards.has(id)) continue;
    seenRewards.add(id);
    rewards.push({ id, name });
  }
  return {
    id: finiteNumber(raw.id),
    name: String(raw.name ?? ""),
    level: finiteNumber(raw.level),
    member: raw.member === true,
    ready: raw.completable === true,
    needs: tidyNeeds(raw.requirements),
    rewards,
  };
}

export function tidyBagReply(raw: unknown): VaultItem[] {
  const rec = isRecord(raw) ? raw : {};
  const inv = isRecord(rec.inventory) ? rec.inventory : {};
  return tidyUniqueItems(objectList(inv.items));
}

export function tidyBankLoaded(bank: Record<string, unknown>): BankReadData {
  return {
    loaded: true,
    asOf: finiteNumber(bank.asOf),
    used: finiteNumber(bank.used),
    slots: finiteNumber(bank.slots),
    items: tidyUniqueItems(objectList(bank.items)),
  };
}

export function tidyBankCached(gearRaw: unknown): BankReadData {
  const gear = isRecord(gearRaw) ? gearRaw : {};
  return {
    loaded: false,
    asOf: finiteNumber(gear.bankAsOf),
    items: tidyUniqueItems(
      objectList(gear.items).filter((i) => i.where === "bank"),
      (item) => ({ ...item, quantity: 1 }),
    ),
  };
}

export function tidyLoadouts(raw: unknown): LoadoutsReadData {
  const read = isRecord(raw) ? raw : {};
  const seen = new Set<string>();
  const list: LoadoutEntry[] = [];
  for (const l of objectList(read.loadouts)) {
    const id = typeof l.id === "string" ? l.id : "";
    if (!id || seen.has(id)) continue;
    seen.add(id);
    list.push({
      id,
      name: String(l.name ?? ""),
      source: String(l.source ?? ""),
      worn: l.worn === true,
      items: objectList(l.items).map((i) => ({
        name: String(i.name ?? ""),
        place: String(i.place ?? ""),
      })),
    });
  }
  return {
    problems: stringList(read.problems),
    list,
  };
}

export function tidyDrops(dropsRaw: unknown, tempRaw: unknown): DropsReadData {
  const drops = isRecord(dropsRaw) ? dropsRaw : {};
  const bag = isRecord(tempRaw) ? tempRaw : {};
  const temp = isRecord(bag.temp) ? bag.temp : {};
  const refused = new Set<number>();
  if (Array.isArray(drops.refused)) {
    for (const rawId of drops.refused) {
      const id = parsePositiveId(rawId);
      if (id != null) refused.add(id);
    }
  }
  return {
    items: tidyUniqueItems(objectList(drops.items)),
    refused,
    temp: tidyUniqueItems(objectList(temp.items)),
    takes: drops.running === true ? stringList(drops.names) : [],
    rest: drops.running === true && drops.rejectElse === true,
    all: drops.acceptAll === true,
    ac: drops.acceptAc === true,
    none: drops.rejectAll === true,
  };
}

export function tidyQuests(raw: unknown): QuestsReadData {
  const read = isRecord(raw) ? raw : {};
  const seenQuests = new Set<number>();
  const list: QuestEntry[] = [];
  for (const q of objectList(read.quests)) {
    const id = parsePositiveId(q.id);
    if (id == null || seenQuests.has(id)) continue;
    seenQuests.add(id);
    list.push({ ...tidyQuest(q), id });
  }
  const seenAuto = new Set<number>();
  const auto: number[] = [];
  if (Array.isArray(read.registered)) {
    for (const rawId of read.registered) {
      const id = parsePositiveId(rawId);
      if (id == null || seenAuto.has(id)) continue;
      seenAuto.add(id);
      auto.push(id);
    }
  }
  return { list, auto };
}

export function tidyQuestLookup(raw: unknown): QuestLookupResult | null {
  const rec = isRecord(raw) ? raw : {};
  const q = objectList(rec.quests)[0];
  if (!q) return null;
  const id = parsePositiveId(q.id);
  if (id == null) return null;
  return {
    id,
    name: String(q.name ?? ""),
    level: finiteNumber(q.level),
    member: q.member === true,
    needs: objectList(q.requirements).map(
      (r) => `${fmt(finiteNumber(r.quantity))} ${String(r.name ?? "")}`,
    ),
  };
}

export async function readBotLoadouts(
  id: string,
  signal?: AbortSignal,
): Promise<LoadoutsReadData> {
  return tidyLoadouts(
    await getJson<unknown>(botPath(id, "/loadouts"), signal),
  );
}

/** "Lv 100 Dauntless", "Dauntless", "Lv 100", or "" when unenhanced/non-wearable. */
export function enhLabel(i: Pick<VaultItem, "slot" | "level" | "enhancement">): string {
  if (!i.slot) return "";
  if (i.level > 0 && i.enhancement) return `Lv ${i.level} ${i.enhancement}`;
  if (i.enhancement) return i.enhancement;
  if (i.level > 0) return `Lv ${i.level}`;
  return "";
}

/** "Sword · Lv 100 Dauntless · AC", omitting unknown/unenhanced parts. */
export function itemAbout(
  i: Pick<VaultItem, "category" | "slot" | "level" | "enhancement" | "ac">,
): string {
  return [i.category, enhLabel(i), i.ac ? "AC" : ""].filter(Boolean).join(" · ");
}

export function itemAmount(i: Pick<VaultItem, "quantity" | "max">): string {
  if (i.max > 1) return `${fmt(i.quantity)} / ${fmt(i.max)}`;
  if (i.quantity > 1) return fmt(i.quantity);
  return "";
}

export interface VaultListFilter {
  q: string;
  kind: VaultItemKind;
  order: VaultSortOrder;
}

export function filterAndSortItems(
  items: readonly VaultItem[],
  filter: VaultListFilter,
): VaultItem[] {
  const q = filter.q.trim().toLowerCase();
  const kindSpec =
    VAULT_KINDS.find(([id]) => id === filter.kind) ?? VAULT_KINDS[0];
  const orderSpec = Object.hasOwn(VAULT_ORDERS, filter.order)
    ? VAULT_ORDERS[filter.order]
    : VAULT_ORDERS.name;
  return items
    .filter(
      (i) =>
        kindSpec[2](i) &&
        (!q ||
          `${i.name} ${i.category} ${i.enhancement} ${enhLabel(i)}`
            .toLowerCase()
            .includes(q) ||
          String(i.id) === q),
    )
    .sort(orderSpec[1]);
}

export function bankAge(asOf: number, now: number): string {
  if (!asOf) return "";
  const age = now - asOf;
  return age < 120_000 ? "just now" : `${span(age)} ago`;
}

export function missingLoadoutItems(set: LoadoutEntry): string[] {
  return set.items
    .filter((i) => i.place === "missing")
    .map((i) => i.name);
}

export function formatNamesList(all: readonly string[], most = 6): string {
  return all.length > most
    ? `${all.slice(0, most).join(", ")} and ${fmt(all.length - most)} more`
    : all.join(", ");
}

export function alsoStopped(reply: CommandReply): string {
  return typeof reply.stoppedScript === "string" && reply.stoppedScript
    ? ` ${reply.stoppedScript} is stopped.`
    : "";
}

export function formatShortEquipErrors(reply: CommandReply): string[] {
  const missing = stringList(reply.missing).map(
    (name) => `${name} (not owned)`,
  );
  const failed = objectList(reply.failed).map(
    (f) => `${String(f.item ?? "")} (${String(f.reason ?? "")})`,
  );
  return [...missing, ...failed];
}

export interface VaultActionReport {
  readonly text: string;
  readonly here?: boolean;
  readonly bad?: boolean;
  readonly of?: string;
}

export function formatEquipReport(
  reply: CommandReply,
  name: string,
  whole: boolean,
): VaultActionReport {
  const missed = formatShortEquipErrors(reply);
  if (missed.length > 0) {
    const partial =
      whole &&
      stringList(reply.equipped).length + stringList(reply.alreadyWorn).length >
        0;
    return {
      text: `${name} ${partial ? "was only partially equipped" : "couldn't be equipped"}: ${missed.join(", ")}.${alsoStopped(reply)}`,
      here: true,
      bad: true,
    };
  }
  const from = stringList(reply.fromBank).length
    ? " (withdrawn from bank)"
    : "";
  return {
    text: `${name} ${stringList(reply.equipped).length ? `equipped${from}` : "is already equipped"}.${alsoStopped(reply)}`,
  };
}

/** Why a bot's equip didn't fully work, for the bulk progress bar. */
export function notAllEquipReport(reply: CommandReply): string {
  const missed = formatShortEquipErrors(reply);
  return missed.length > 0 ? `missing: ${formatNamesList(missed, 3)}` : "";
}

export function formatMoveReport(
  where: "bank" | "bag",
  reply: CommandReply,
): VaultActionReport {
  const item = String(reply.item ?? "");
  if (reply.moved === true) {
    return { text: `Moved ${item} to ${where}.${alsoStopped(reply)}` };
  }
  return {
    text: `${capSentence(reply.message ?? "Couldn't move item")}${alsoStopped(reply)}`,
    here: true,
    bad: true,
    of: item,
  };
}

export function formatDepositAcMiscReport(
  reply: CommandReply,
): VaultActionReport {
  const banked = stringList(reply.banked);
  const left = finiteNumber(reply.left);
  const rest = left
    ? ` ${plural(left, "item remains", "items remain")} in your bag — click again to bank the rest.`
    : "";
  return {
    text: `${banked.length > 0 ? `Banked ${formatNamesList(banked)}.` : left > 0 ? "Couldn't bank any items." : "No AC misc items to bank."}${rest}${alsoStopped(reply)}`,
    here: true,
    bad: banked.length === 0 && left > 0,
  };
}

export function formatDropReport(
  did: "picked up" | "rejected",
  reply: CommandReply,
): VaultActionReport {
  const left = objectList(reply.left);
  const taken = stringList(reply.picked);
  const gone = stringList(reply.rejected);
  const done = [
    taken.length > 0 && `Picked up ${formatNamesList(taken)}.`,
    gone.length > 0 && `Rejected ${formatNamesList(gone)}.`,
  ]
    .filter(Boolean)
    .join(" ");
  const rest =
    left.length > 0
      ? `${done ? " " : ""}Not ${did}: ${formatNamesList(left.map((l) => `${String(l.item ?? "")} (${String(l.reason ?? "")})`))}.`
      : "";
  return {
    text: `${done}${rest}` || "No drops left.",
    here: true,
    bad: left.length > 0,
  };
}

export function formatSinglePickupReport(reply: CommandReply): VaultActionReport {
  const picked = stringList(reply.picked);
  if (picked.length > 0) {
    return { text: `Picked up ${picked[0]}.` };
  }
  const firstLeft = objectList(reply.left)[0];
  const reason = String(firstLeft?.reason ?? "wasn't picked up");
  return {
    text: capSentence(`It ${reason}`.replace(/^It the /, "The ")),
    here: true,
    bad: true,
    of: firstLeft?.item != null ? String(firstLeft.item) : "",
  };
}

export function vaultReadKey(name: VaultReadName, s: Snapshot): string {
  switch (name) {
    case "bag":
      return `${s.inventory.used} ${s.stats.drops} ${s.stats.questsCompleted} ${s.class ?? ""} ${(s.equipment ?? []).join()}`;
    case "bank":
      return "";
    case "sets":
      return `${s.class ?? ""} ${(s.equipment ?? []).join()}`;
    case "drops":
      return `${s.pendingDrops ?? 0} ${s.stats.drops} ${s.stats.questsCompleted}`;
    case "quests":
      return `${(s.quests ?? []).join()} ${s.stats.drops} ${s.stats.questsCompleted}`;
  }
}

const ROUTE_INVALIDATIONS: readonly (readonly [string, readonly VaultReadName[]])[] =
  [
    ["/loadout/save", ["sets"]],
    ["/drops/", ["drops", "bag", "quests"]],
    ["/quest", ["quests", "drops", "bag"]],
    ["", ["bag", "bank", "sets"]],
  ];

export function vaultChangesForRoute(route: string): readonly VaultReadName[] {
  const match = ROUTE_INVALIDATIONS.find(([prefix]) =>
    route.startsWith(prefix),
  );
  return match ? match[1] : ["bag", "bank", "sets"];
}

export const PLACE_TO_TAB: Readonly<Record<string, VaultTab>> = {
  bag: "bag",
  sets: "bag",
  bank: "bank",
  load: "bank",
  drop: "drops",
  drops: "drops",
  quest: "quests",
  accept: "quests",
};

export interface BulkLoadoutRead {
  readonly list: readonly LoadoutEntry[];
  readonly failed?: string;
}

export interface BulkLoadoutChoice {
  readonly key: string;
  readonly name: string;
  readonly label: string;
  readonly of: Map<string, LoadoutEntry>;
}

/**
 * Aggregates loadouts across selected bots for the bulk Equip Loadout dialog.
 * Account and army loadouts with the same name collapse into one choice; CoreBots roles stay separate.
 */
export function aggregateBulkLoadouts(
  bots: readonly Pick<BotEntry, "id">[],
  reads: ReadonlyMap<string, BulkLoadoutRead>,
): BulkLoadoutChoice[] {
  const sets = new Map<string, BulkLoadoutChoice>();
  for (const b of bots) {
    const read = reads.get(b.id);
    if (!read) continue;
    for (const set of read.list) {
      const key =
        set.source === "cbo" ? set.id.toLowerCase() : set.name.toLowerCase();
      let at = sets.get(key);
      if (!at) {
        at = {
          key,
          name: set.source === "cbo" ? set.id : set.name,
          label: set.source === "cbo" ? `${set.name} (CoreBots)` : set.name,
          of: new Map(),
        };
        sets.set(key, at);
      }
      at.of.set(b.id, set);
    }
  }
  return [...sets.values()].sort(
    (a, b) => b.of.size - a.of.size || compare(a.label, b.label),
  );
}
