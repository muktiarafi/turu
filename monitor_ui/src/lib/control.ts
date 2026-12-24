// Pure helpers for the Control section: map/skill/option reply sanitization,
// Move jump-vs-join detection, monster grouping, number validation, and raw packet history.

import type { NumberOptionSpec } from "./contracts";
import { store } from "./format";
import { roomless } from "./model";
import { parseWholeInt } from "./scriptOptions";
import type {
  BotEntry,
  Capabilities,
  GameOptionsMap,
  MapMonster,
  MapReadData,
  RawPacketHistoryItem,
  RawPacketTarget,
  SkillSlot,
} from "./types";

/** The pads the Jump window offers when it doesn't know a cell's own. */
export const PADS = [
  "Spawn",
  "Center",
  "Left",
  "Right",
  "Up",
  "Down",
  "Top",
  "Bottom",
] as const;

export const PACKET_HISTORY_KEY = "turu-monitor-packets";
export const MAX_PACKET_HISTORY = 10;

export const RAW_KINDS: Readonly<
  Record<RawPacketTarget, readonly (readonly [string, string])[]>
> = {
  server: [
    ["String", "String (%xt%)"],
    ["Xt", "Xt"],
  ],
  client: [
    ["str", "String (str)"],
    ["json", "JSON"],
    ["xml", "XML"],
  ],
};

function objectList(value: unknown): Record<string, unknown>[] {
  return Array.isArray(value)
    ? value.filter(
        (v): v is Record<string, unknown> =>
          Boolean(v) && typeof v === "object" && !Array.isArray(v),
      )
    : [];
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

/** Ensures a message ends with sentence punctuation. */
export const sentence = (text: unknown): string =>
  String(text ?? "")
    .trim()
    .replace(/[^.!?]$/, "$&.");

export const sameText = (a: unknown, b: unknown): boolean =>
  String(a ?? "")
    .trim()
    .toLowerCase() ===
  String(b ?? "")
    .trim()
    .toLowerCase();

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

export function tidyMap(read: unknown): MapReadData {
  const rec = isRecord(read) ? read : {};
  const cells = Array.isArray(rec.cells)
    ? [
        ...new Set(
          rec.cells.filter((c): c is string => typeof c === "string" && c.length > 0),
        ),
      ]
    : [];
  const monsters: MapMonster[] = [];
  for (const group of objectList(rec.monsters)) {
    const cell = String(group.cell ?? "");
    for (const m of objectList(group.monsters)) {
      const id = parsePositiveId(m.mapId);
      const name = String(m.name ?? "");
      if (id == null || name.length === 0) continue;
      monsters.push({ cell, id, name });
    }
  }
  return { cells, monsters };
}

export function tidyBar(read: unknown): readonly SkillSlot[] {
  const rec = isRecord(read) ? read : {};
  const slots = objectList(rec.slots);
  return [1, 2, 3, 4, 5].map((slot) => {
    const s = slots.find((item) => item.slot === slot);
    return {
      slot,
      name: String(s?.name ?? ""),
      empty: !s || s.empty === true,
    };
  });
}

export function tidyOptions(read: unknown): GameOptionsMap {
  if (!isRecord(read)) {
    throw new Error("the answer has no options");
  }
  return read;
}

export interface MonsterGroup {
  readonly here: MapMonster[];
  readonly all: MapMonster[];
}

/** Groups monsters by name preserving map order, splitting current-cell monsters from the rest. */
export function groupMonsters(
  monsters: readonly MapMonster[],
  currentCell: string,
): Map<string, MonsterGroup> {
  const names = new Map<string, MonsterGroup>();
  for (const m of monsters) {
    let at = names.get(m.name);
    if (!at) {
      at = { here: [], all: [] };
      names.set(m.name, at);
    }
    at.all.push(m);
    if (sameText(m.cell, currentCell)) {
      at.here.push(m);
    }
  }
  return names;
}

/**
 * Whether the Move form jumps inside the current map instead of joining a new map.
 * While a join is in flight, the form stays in join mode until the command completes.
 */
export function isJumpMode(
  mapInput: string,
  currentMap: string,
  joinInFlight: boolean,
): boolean {
  if (joinInFlight) return false;
  const trimmed = mapInput.trim();
  return !trimmed || sameText(roomless(trimmed), roomless(currentMap));
}

export function defaultPad(
  cellInput: string,
  explicitPad: string | null,
  jumping: boolean,
): string {
  if (explicitPad) return explicitPad;
  const trimmed = cellInput.trim();
  return sameText(trimmed, "Enter") || (!trimmed && !jumping)
    ? "Spawn"
    : "Left";
}

export type NumberParseResult =
  | { readonly ok: true; readonly value: number; readonly note: string }
  | { readonly ok: false; readonly error: string };

export function parseNumberOption(
  spec: Pick<NumberOptionSpec, "label" | "min" | "max">,
  rawText: string,
): NumberParseResult {
  const parsed = parseWholeInt(rawText);
  if (parsed == null) {
    return {
      ok: false,
      error: `${spec.label} must be a whole number between ${spec.min} and ${spec.max}.`,
    };
  }
  const value = Math.min(spec.max, Math.max(spec.min, parsed));
  const note =
    value === parsed
      ? ""
      : `${spec.label} must be between ${spec.min} and ${spec.max} — set to ${value}.`;
  return { ok: true, value, note };
}

export function canRawPackets(
  bot: BotEntry,
  hostCaps: Capabilities | null | undefined,
): boolean {
  return (
    Boolean(hostCaps?.allowRawPackets) &&
    (!bot.machine || Boolean(bot.capabilities?.allowRawPackets))
  );
}

export function isValidRawKind(
  target: RawPacketTarget,
  kind: string,
): boolean {
  return RAW_KINDS[target].some(([v]) => v === kind);
}

export function loadPacketHistory(): RawPacketHistoryItem[] {
  try {
    const raw: unknown = JSON.parse(store.get(PACKET_HISTORY_KEY) || "[]");
    if (!Array.isArray(raw)) return [];
    const seen = new Set<string>();
    const out: RawPacketHistoryItem[] = [];
    for (const item of raw) {
      if (!isRecord(item)) continue;
      const target = item.target;
      const kind = item.kind;
      const packet = item.packet;
      if (
        (target === "server" || target === "client") &&
        typeof kind === "string" &&
        typeof packet === "string" &&
        isValidRawKind(target, kind)
      ) {
        const dedupeKey = `${target}\0${kind}\0${packet}`;
        if (seen.has(dedupeKey)) continue;
        seen.add(dedupeKey);
        out.push({ target, kind, packet });
        if (out.length >= MAX_PACKET_HISTORY) break;
      }
    }
    return out;
  } catch {
    return [];
  }
}

export function savePacketHistory(items: readonly RawPacketHistoryItem[]): void {
  store.set(PACKET_HISTORY_KEY, items.length > 0 ? JSON.stringify(items) : null);
}

export function recordPacketHistory(
  existing: readonly RawPacketHistoryItem[],
  entry: RawPacketHistoryItem,
): RawPacketHistoryItem[] {
  return [
    entry,
    ...existing.filter(
      (x) =>
        !(
          x.target === entry.target &&
          x.kind === entry.kind &&
          x.packet === entry.packet
        ),
    ),
  ].slice(0, MAX_PACKET_HISTORY);
}
