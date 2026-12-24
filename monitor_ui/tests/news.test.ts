// Port of tools/monitor/news.test.mjs covering Turu Monitor & Control notification logic.

import { describe, expect, it } from "vitest";
import {
  compose,
  listed,
  setPref,
  support,
  tidyPrefs,
  wanted,
  watcher,
  type BotNewsItem,
  type NewsBatch,
} from "../src/lib/news";
import type {
  BotEvent,
  BotNewsSource,
  MachineTrouble,
  MonitorNewsState,
} from "../src/lib/types";

const T = 1_700_000_000_000;
const event = (seq: number, at: number, kind: string, text = kind): BotEvent => ({
  seq,
  at,
  kind,
  text,
});
const bot = (
  recent: readonly BotEvent[],
  more: Partial<BotNewsSource> = {},
): BotNewsSource => ({
  id: "a",
  online: true,
  stalledSince: null,
  lastSeen: T,
  recent,
  snapshot: { name: "Questwalker", sampledAt: T },
  ...more,
});
const state = (now: number, ...bots: BotNewsSource[]): MonitorNewsState => ({
  now,
  bots,
});
const kinds = (news: readonly NewsBatch[]): string[] =>
  news.flatMap((n) => n.items.map((i) => i.event));

describe("news watcher & notification preferences", () => {
  it("treats initial events as already seen and never notifies twice", () => {
    const w = watcher();
    const old = event(3, T, "death");
    const next = event(4, T + 5000, "scriptError", "Farm failed: no map");
    expect(w.scan(state(T, bot([old])), 0)).toEqual([]);
    expect(kinds(w.scan(state(T + 5000, bot([next, old])), 5000))).toEqual([
      "scriptError",
    ]);
    // Reconnect with the same state or re-scanning the bot's events repeats nothing.
    expect(w.scan(state(T + 9000, bot([next, old])), 9000)).toEqual([]);
  });

  it("emits multiple events oldest first and ignores non-notifying kinds", () => {
    const w = watcher();
    w.scan(state(T, bot([])), 0);
    const recent = [
      event(2, T + 3, "drop", "Void Aura x1"),
      event(1, T + 2, "login"),
      event(0, T + 1, "death"),
    ];
    expect(kinds(w.scan(state(T + 5, bot(recent)), 5))).toEqual([
      "death",
      "drop",
    ]);
  });

  it("recognizes sequence numbers restarting after a Turu restart", () => {
    const w = watcher();
    w.scan(state(T, bot([event(50, T, "death")])), 0);
    expect(
      kinds(w.scan(state(T + 9000, bot([event(0, T + 8000, "death")])), 9000)),
    ).toEqual(["death"]);
  });

  it("repeats nothing when the clock steps back or numbers arrive out of order", () => {
    const w = watcher();
    const death = event(10, T + 1000, "death");
    w.scan(state(T, bot([event(9, T, "login")])), 0);
    expect(kinds(w.scan(state(T + 1000, bot([death])), 1000))).toEqual([
      "death",
    ]);
    const back = bot([event(11, T + 950, "logout"), death]);
    expect(kinds(w.scan(state(T + 1000, back), 2000))).toEqual(["logout"]);
    expect(w.scan(state(T + 2000, back), 3000)).toEqual([]);
    expect(w.scan(state(T + 3000, back), 4000)).toEqual([]);
    const odd = bot([event(1, T, "login"), event(12, T + 5000, "death")]);
    w.scan(state(T + 5000, odd), 5000);
    expect(w.scan(state(T + 6000, odd), 6000)).toEqual([]);
  });

  it("only notifies very recent events for a bot that appears later", () => {
    const w = watcher();
    w.scan(state(T), 0);
    const late = bot([
      event(1, T + 99_000, "death"),
      event(0, T, "scriptError"),
    ]);
    expect(kinds(w.scan(state(T + 100_000, late), 100_000))).toEqual(["death"]);
  });

  it("notifies stalls, disconnects, and frozen games once each and never when pre-existing", () => {
    const w = watcher();
    const stalled = { stalledSince: T - 1 };
    expect(w.scan(state(T, bot([], stalled)), 0)).toEqual([]);
    expect(w.scan(state(T + 1, bot([], stalled)), 1)).toEqual([]);
    expect(
      kinds(w.scan(state(T + 2, bot([], { stalledSince: T + 2 })), 2)),
    ).toEqual(["gains"]);
    expect(w.scan(state(T + 3, bot([], { stalledSince: T + 2 })), 3)).toEqual(
      [],
    );
    expect(
      kinds(w.scan(state(T + 4, bot([])), 4, { late: () => true })),
    ).toEqual(["connection"]);
    expect(w.scan(state(T + 5, bot([])), 5, { late: () => true })).toEqual([]);
    const gone = bot([], { online: false, lastSeen: T + 200_000 });
    expect(kinds(w.scan(state(T + 200_000, gone), 200_000))).toEqual([
      "connection",
    ]);
    expect(w.scan(state(T + 200_001, gone), 200_001)).toEqual([]);
  });

  it("ignores a game already frozen on page open, then notifies if it freezes later", () => {
    const w = watcher();
    const frozen = bot([]);
    const later = {
      ...bot([]),
      snapshot: { name: "Questwalker", sampledAt: T + 70_000 },
    };
    expect(w.scan(state(T + 60_000, frozen), 0)).toEqual([]);
    expect(
      w.scan(state(T + 76_000, frozen), 16_000, { late: () => true }),
    ).toEqual([]);
    w.scan(state(T + 80_000, later), 20_000);
    expect(
      kinds(w.scan(state(T + 100_000, later), 40_000, { late: () => true })),
    ).toEqual(["connection"]);
  });

  it("deduplicates a lost connection followed closely by relogin", () => {
    const w = watcher();
    w.scan(state(T, bot([])), 0);
    const recent = [
      event(1, T + 4000, "relogin"),
      event(0, T + 1000, "connectionLost"),
    ];
    expect(kinds(w.scan(state(T + 5000, bot(recent)), 5000))).toEqual([
      "connectionLost",
    ]);
  });

  it("notifies machine trouble when it starts, not when already present on page open", () => {
    const w = watcher();
    const machines: MachineTrouble[] = [
      {
        host: "vps-1",
        who: "vps-1",
        kind: "bad",
        about: "memory",
        why: "Almost out of memory",
      },
    ];
    const s = state(T);
    expect(w.scan(s, 0, { machines })).toEqual([]);
    expect(w.scan(s, 30_000, { machines })).toEqual([]);
    const cpu: MachineTrouble = { ...machines[0], about: "cpu" };
    expect(kinds(w.scan(s, 31_000, { machines: [...machines, cpu] }))).toEqual(
      ["cpu"],
    );
    const tags = ["a", "b"].map(
      (id) =>
        compose(
          null,
          w.scan(s, 31_500, {
            machines: [...machines, cpu, { ...cpu, id }],
          })[0].items,
          false,
        ).tag,
    );
    expect(tags[0]).not.toEqual(tags[1]);
    // Brief disappearance counts as the same trouble.
    w.scan(s, 32_000, { machines });
    expect(w.scan(s, 60_000, { machines: [...machines, cpu] })).toEqual([]);
    // Sleep / disconnect gap keeps existing trouble active.
    const asleep = 60_000 + 15 * 60_000;
    expect(w.scan(s, asleep, { machines: [...machines, cpu] })).toEqual([]);
    // Gone for >10 min with regular polls resets it.
    for (let at = asleep; at < asleep + 11 * 60_000; at += 60_000) {
      w.scan(s, at, { machines });
    }
    expect(
      kinds(w.scan(s, asleep + 11 * 60_000, { machines: [cpu] })),
    ).toEqual(["cpu"]);
  });

  it("respects per-bot mute and restores per-bot overrides when unmuted", () => {
    const prefs = tidyPrefs({ on: true });
    const error = { kind: "script" as const, text: "x" };
    const death = { kind: "death" as const, text: "Died" };
    expect(wanted(prefs, "Questwalker", error)).toBe(true);
    expect(wanted(prefs, "Questwalker", death)).toBe(false);
    setPref(prefs, "Questwalker", {
      own: { ...prefs.tell, death: true, script: false },
    });
    expect(wanted(prefs, "QUESTWALKER", death)).toBe(true);
    expect(wanted(prefs, "Questwalker", error)).toBe(false);
    setPref(prefs, "Questwalker", { muted: true });
    expect(wanted(prefs, "Questwalker", death)).toBe(false);
    expect(wanted(prefs, "Miravane", error)).toBe(true);
    setPref(prefs, "Questwalker", { muted: false });
    expect(wanted(prefs, "Questwalker", death)).toBe(true);
    setPref(prefs, "Questwalker", { own: null });
    expect(Object.keys(prefs.bots)).toEqual([]);
  });

  it("filters drops by substring watch list", () => {
    const prefs = tidyPrefs({
      tell: { drops: "list" },
      items: "void aura, ,Larva",
    });
    const drop = (text: string) =>
      wanted(prefs, "Questwalker", { kind: "drops", text });
    expect(drop("Void Aura x3")).toBe(true);
    expect(drop("Nulgath Larvae x1")).toBe(true);
    expect(drop("Gem of Nulgath x1")).toBe(false);
    expect(listed("", "Void Aura")).toBe(false);
    expect(listed(" , ", "Void Aura")).toBe(false);
  });

  it("handles malformed saved preferences and prototype-key names safely", () => {
    for (const saved of [
      null,
      3,
      [],
      { tell: 1, bots: [], items: 4 },
      { bots: { b: 1, a: { own: { drops: "x", death: 1 } } } },
    ]) {
      const prefs = tidyPrefs(saved);
      expect(prefs.on).toBe(false);
      expect(wanted(prefs, "constructor", { kind: "script", text: "" })).toBe(
        true,
      );
      setPref(prefs, "__proto__", { muted: true });
      expect(
        wanted(
          tidyPrefs(JSON.parse(JSON.stringify(prefs))),
          "__proto__",
          { kind: "script", text: "" },
        ),
      ).toBe(false);
    }
  });

  it("scrubs names in streamer mode while preserving deduplication tags", () => {
    const items: BotNewsItem[] = [
      {
        kind: "script",
        event: "scriptError",
        text: "Farm failed: Questwalker isn't in Moonfarer's room",
        at: T,
        seq: 4,
      },
    ];
    const open = compose("Questwalker", items, false);
    const hidden = compose("Questwalker", items, true);
    expect([open.title, open.body]).toEqual(["Questwalker", items[0].text]);
    expect([hidden.title, hidden.body]).toEqual([
      "One of your bots",
      "Its script failed",
    ]);
    expect(open.tag).toEqual(hidden.tag);

    const many = compose(
      "Questwalker",
      Array.from({ length: 5 }, (_, i) => ({
        kind: "drops" as const,
        event: "drop",
        text: `Gem x${i}`,
        at: T,
        seq: i,
      })),
      false,
    );
    expect(many.body.split("\n")).toEqual([
      "Dropped Gem x0",
      "Dropped Gem x1",
      "Dropped Gem x2",
      "and 2 more",
    ]);
  });

  it("explains why notifications are unavailable on unsupported contexts", () => {
    const fine = {
      secure: true,
      api: true,
      permission: "default",
      apple: false,
      standalone: false,
      port: "9121",
    };
    expect(support(fine).can).toBe(true);
    expect(support({ ...fine, secure: false }).command).toMatch(
      /^tailscale serve --bg 9121$/,
    );
    expect(support({ ...fine, api: false, apple: true }).why).toMatch(
      /Home Screen/,
    );
    expect(support({ ...fine, permission: "denied" }).why).toMatch(
      /blocks them/,
    );
  });
});
