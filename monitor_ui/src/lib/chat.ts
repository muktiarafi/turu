// Pure Chat helpers: channel definitions, input sanitization, SSE line normalization,
// day headings, and send feedback strings. Zero DOM globals so Vitest runs directly in Node.

import type { ChatChannel, ChatLine } from "./types";

export const CHAT_CHANNELS: readonly (readonly [ChatChannel, string, string])[] = [
  ["zone", "Zone", "Send to zone"],
  ["party", "Party", "Send to party"],
  ["guild", "Guild", "Send to guild"],
  ["whisper", "Whisper", "Send whisper"],
];

export const CHAT_CHANNEL_LABELS: Readonly<Record<ChatChannel, string>> = {
  zone: "Zone",
  party: "Party",
  guild: "Guild",
  whisper: "Whisper",
};

export const CHAT_CHANNEL_PLACEHOLDERS: Readonly<Record<ChatChannel, string>> = {
  zone: "Send to zone",
  party: "Send to party",
  guild: "Send to guild",
  whisper: "Send whisper",
};

/** Lines kept on the page: matches `bot/src/chat.rs::KEPT`. */
export const CHAT_LINES_LIMIT = 300;

/** How long the game has to echo a sent line before showing an explanatory hint. */
export const CHAT_ECHO_MS = 10_000;

/** Why a line the game accepted may never appear in chat. */
export const CHAT_UNSEEN_HINT: Readonly<Record<ChatChannel, string>> = {
  zone: "Message hasn't appeared in chat yet — the game may have filtered or rate-limited it.",
  party: "Message didn't appear — this bot may not be in a party.",
  guild: "Message didn't appear — this bot may not be in a guild.",
  whisper: "Message didn't appear — that player may be offline.",
};

const SLASH_SENT_TEXT: Readonly<Record<ChatChannel, string>> = {
  zone: "Sent to zone.",
  party: "Sent to party.",
  guild: "Sent to guild.",
  whisper: "Whisper sent.",
};

export function isChatChannel(name: unknown): name is ChatChannel {
  return typeof name === "string" && Object.hasOwn(CHAT_CHANNEL_LABELS, name);
}

/** Strips hidden control / BiDi characters matching `bot/src/chat.rs::is_hidden`. */
export function cleanTypedChat(text: string): string {
  return text
    .replace(/[\p{Cc}\u061C\u200E\u200F\u2028-\u202E\u2066-\u2069]/gu, "")
    .trim();
}

export function isSlashWhisper(text: string): boolean {
  return /^\/w/i.test(cleanTypedChat(text));
}

export function chatLineKey(line: Pick<ChatLine, "seq" | "at">): string {
  return `${line.seq} ${line.at}`;
}

function strictFiniteNumber(value: unknown): number | null {
  if (value == null || value === "" || typeof value === "boolean") return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

export function tidyChatLines(raw: unknown): ChatLine[] {
  if (!Array.isArray(raw)) return [];
  const out: ChatLine[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const rec = item as Record<string, unknown>;
    const seq = strictFiniteNumber(rec.seq);
    const at = strictFiniteNumber(rec.at);
    if (seq == null || at == null) continue;
    out.push({
      seq,
      at,
      region: isChatChannel(rec.region) ? rec.region : "zone",
      sender: rec.sender == null ? "" : String(rec.sender),
      to: rec.to == null ? "" : String(rec.to),
      text: rec.text == null ? "" : String(rec.text),
      mine: rec.mine === true,
    });
  }
  return out;
}

/**
 * Merges incoming SSE lines onto the current buffer (or replaces on the initial snapshot),
 * deduplicating `(seq, at)` keys so malformed/replayed payloads never crash keyed `{#each}`,
 * and capping to `CHAT_LINES_LIMIT`.
 */
export function mergeChatLines(
  existing: readonly ChatLine[] | null,
  incoming: readonly ChatLine[],
  isFirst: boolean,
): { readonly lines: ChatLine[]; readonly added: number } {
  const base = isFirst || existing == null ? [] : existing;
  const seen = new Set<string>();
  const merged: ChatLine[] = [];
  for (const line of base) {
    const key = chatLineKey(line);
    if (seen.has(key)) continue;
    seen.add(key);
    merged.push(line);
  }
  let added = 0;
  for (const line of incoming) {
    const key = chatLineKey(line);
    if (seen.has(key)) continue;
    seen.add(key);
    merged.push(line);
    added += 1;
  }
  const capped =
    merged.length > CHAT_LINES_LIMIT
      ? merged.slice(merged.length - CHAT_LINES_LIMIT)
      : merged;
  return { lines: capped, added };
}

export function dayKey(at: number): string {
  return new Date(at).toDateString();
}

/** Returns the day separator label before `line`, or `null` when it shares the previous day. */
export function daySeparatorLabel(
  at: number,
  prevAt: number | undefined,
  todayKey: string,
): string | null {
  const cur = dayKey(at);
  const before = prevAt != null ? dayKey(prevAt) : todayKey;
  if (cur === before) return null;
  if (cur === todayKey) return "Today";
  return new Date(at).toLocaleDateString([], {
    weekday: "long",
    day: "numeric",
    month: "long",
  });
}

export function sentSlashFeedback(region: ChatChannel): string {
  return SLASH_SENT_TEXT[region];
}

export function formatChatError(message: string): string {
  const trimmed = message.trim();
  if (!trimmed) return "Message wasn't sent.";
  const capped = `${trimmed.charAt(0).toUpperCase()}${trimmed.slice(1)}`;
  return /[.!?]$/.test(capped) ? capped : `${capped}.`;
}
