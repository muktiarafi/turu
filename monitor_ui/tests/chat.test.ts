import { describe, expect, it } from "vitest";
import {
  CHAT_LINES_LIMIT,
  cleanTypedChat,
  dayKey,
  daySeparatorLabel,
  formatChatError,
  isChatChannel,
  isSlashWhisper,
  mergeChatLines,
  sentSlashFeedback,
  tidyChatLines,
} from "../src/lib/chat";

describe("chat helpers", () => {
  it("validates channels safely without prototype collisions", () => {
    expect(isChatChannel("zone")).toBe(true);
    expect(isChatChannel("party")).toBe(true);
    expect(isChatChannel("guild")).toBe(true);
    expect(isChatChannel("whisper")).toBe(true);
    expect(isChatChannel("toString")).toBe(false);
    expect(isChatChannel("constructor")).toBe(false);
    expect(isChatChannel(null)).toBe(false);
  });

  it("strips hidden control and BiDi characters matching bot/src/chat.rs", () => {
    expect(cleanTypedChat("  \u200E\u200F\u202E/w Hero hello\u0007  ")).toBe(
      "/w Hero hello",
    );
    expect(cleanTypedChat("\u2066\u061C\t  ")).toBe("");
    expect(isSlashWhisper("\u200E/w Questwalker hi")).toBe(true);
    expect(isSlashWhisper("/W Questwalker hi")).toBe(true);
    expect(isSlashWhisper("/p hi")).toBe(false);
    expect(isSlashWhisper("hello /w")).toBe(false);
  });

  it("normalizes remote chat lines defensively and drops malformed entries", () => {
    const lines = tidyChatLines([
      null,
      "bad",
      { seq: "NaN", at: 100, text: "skip" },
      { seq: 1, at: Number.NaN, text: "skip" },
      { seq: null, at: 100, text: "skip-null-seq" },
      { seq: 1, at: null, text: "skip-null-at" },
      { seq: "", at: 100, text: "skip-empty-seq" },
      { seq: false, at: 100, text: "skip-bool-seq" },
      { seq: 1, at: true, text: "skip-bool-at" },
      {
        seq: 2,
        at: 1_700_000_000_000,
        region: "whisper",
        sender: "Moonfarer",
        to: "Questwalker",
        text: "hi",
        mine: true,
      },
      {
        seq: 3,
        at: 1_700_000_001_000,
        region: "bogus",
        sender: null,
        to: null,
        text: 42,
        mine: "yes",
      },
    ]);
    expect(lines).toEqual([
      {
        seq: 2,
        at: 1_700_000_000_000,
        region: "whisper",
        sender: "Moonfarer",
        to: "Questwalker",
        text: "hi",
        mine: true,
      },
      {
        seq: 3,
        at: 1_700_000_001_000,
        region: "zone",
        sender: "",
        to: "",
        text: "42",
        mine: false,
      },
    ]);
  });

  it("merges chat lines with deduplication, reconnect replacement, and CHAT_LINES_LIMIT cap", () => {
    const first = mergeChatLines(
      null,
      tidyChatLines([
        { seq: 1, at: 1000, region: "zone", sender: "A", text: "one" },
        { seq: 1, at: 1000, region: "zone", sender: "A", text: "dup" },
        { seq: 2, at: 2000, region: "zone", sender: "B", text: "two" },
      ]),
      true,
    );
    expect(first.lines).toHaveLength(2);
    expect(first.added).toBe(2);

    const next = mergeChatLines(
      first.lines,
      tidyChatLines([
        { seq: 2, at: 2000, region: "zone", sender: "B", text: "replay" },
        { seq: 3, at: 3000, region: "party", sender: "C", text: "three" },
      ]),
      false,
    );
    expect(next.lines.map((l) => l.seq)).toEqual([1, 2, 3]);
    expect(next.added).toBe(1);

    // Reconnect snapshot (`isFirst = true`) replaces prior buffer cleanly.
    const reconnected = mergeChatLines(
      next.lines,
      tidyChatLines([
        { seq: 0, at: 9000, region: "zone", sender: "D", text: "fresh" },
      ]),
      true,
    );
    expect(reconnected.lines.map((l) => l.seq)).toEqual([0]);
    expect(reconnected.added).toBe(1);

    const flood = Array.from({ length: CHAT_LINES_LIMIT + 25 }, (_, i) => ({
      seq: i + 10,
      at: 10_000 + i,
      region: "zone" as const,
      sender: "A",
      to: "",
      text: `msg ${i}`,
      mine: false,
    }));
    const capped = mergeChatLines(next.lines, flood, false);
    expect(capped.lines).toHaveLength(CHAT_LINES_LIMIT);
    expect(capped.lines[0].seq).toBe(35);
    expect(capped.lines.at(-1)?.seq).toBe(CHAT_LINES_LIMIT + 34);
  });

  it("formats day separators, slash feedback, and error messages", () => {
    const now = new Date(2026, 11, 24, 15, 0, 0).getTime();
    const today = dayKey(now);
    const earlierToday = new Date(2026, 11, 24, 9, 0, 0).getTime();
    const yesterday = new Date(2026, 11, 23, 21, 0, 0).getTime();

    expect(daySeparatorLabel(earlierToday, undefined, today)).toBeNull();
    expect(daySeparatorLabel(yesterday, undefined, today)).toBeTruthy();
    expect(daySeparatorLabel(yesterday, undefined, today)).not.toBe("Today");
    expect(daySeparatorLabel(earlierToday, yesterday, today)).toBe("Today");
    expect(daySeparatorLabel(now, earlierToday, today)).toBeNull();

    expect(sentSlashFeedback("zone")).toBe("Sent to zone.");
    expect(sentSlashFeedback("whisper")).toBe("Whisper sent.");

    expect(formatChatError("not in game")).toBe("Not in game.");
    expect(formatChatError("Rate limited!")).toBe("Rate limited!");
    expect(formatChatError("  ")).toBe("Message wasn't sent.");
  });
});
