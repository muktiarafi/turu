import { afterEach, describe, expect, it, vi } from "vitest";
import {
  canRawPackets,
  defaultPad,
  groupMonsters,
  isJumpMode,
  isValidRawKind,
  loadPacketHistory,
  MAX_PACKET_HISTORY,
  PACKET_HISTORY_KEY,
  parseNumberOption,
  recordPacketHistory,
  sameText,
  savePacketHistory,
  sentence,
  tidyBar,
  tidyMap,
  tidyOptions,
} from "../src/lib/control";
import type { BotEntry, Capabilities, RawPacketHistoryItem } from "../src/lib/types";

describe("control helpers", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("tidies map cells and monsters defensively, including non-object roots", () => {
    expect(tidyMap(null)).toEqual({ cells: [], monsters: [] });
    expect(tidyMap("bad")).toEqual({ cells: [], monsters: [] });

    const cleaned = tidyMap({
      cells: ["Enter", "r1", "", 42, "Enter", "Boss"],
      monsters: [
        null,
        {
          cell: "r1",
          monsters: [
            { mapId: 1, name: "Slime" },
            { mapId: "2", name: "Big Slime" },
            { mapId: "NaN", name: "Broken" },
            { mapId: null, name: "NullId" },
            { mapId: "", name: "EmptyId" },
            { mapId: false, name: "BoolId" },
            { mapId: 0, name: "ZeroId" },
            { mapId: -1, name: "NegId" },
            { mapId: 3, name: "" },
          ],
        },
        {
          cell: "Boss",
          monsters: [{ mapId: 10, name: "Slime" }],
        },
      ],
    });
    expect(cleaned.cells).toEqual(["Enter", "r1", "Boss"]);
    expect(cleaned.monsters).toEqual([
      { cell: "r1", id: 1, name: "Slime" },
      { cell: "r1", id: 2, name: "Big Slime" },
      { cell: "Boss", id: 10, name: "Slime" },
    ]);
  });

  it("groups monsters into current-cell and map-wide lists preserving order", () => {
    const groups = groupMonsters(
      [
        { cell: "r1", id: 1, name: "Slime" },
        { cell: "r2", id: 2, name: "Slime" },
        { cell: "r2", id: 3, name: "Wolf" },
      ],
      "R1",
    );
    expect([...groups.keys()]).toEqual(["Slime", "Wolf"]);
    expect(groups.get("Slime")?.here.map((m) => m.id)).toEqual([1]);
    expect(groups.get("Slime")?.all.map((m) => m.id)).toEqual([1, 2]);
    expect(groups.get("Wolf")?.here).toEqual([]);
    expect(groups.get("Wolf")?.all.map((m) => m.id)).toEqual([3]);
  });

  it("tidies the 5-slot skill bar including null/malformed roots", () => {
    expect(tidyBar(null)).toEqual([
      { slot: 1, name: "", empty: true },
      { slot: 2, name: "", empty: true },
      { slot: 3, name: "", empty: true },
      { slot: 4, name: "", empty: true },
      { slot: 5, name: "", empty: true },
    ]);

    const slots = tidyBar({
      slots: [
        { slot: 1, name: "Shackle", empty: false },
        { slot: 2, name: "Highlord's Gaze" },
        { slot: 5, name: "", empty: true },
      ],
    });
    expect(slots).toEqual([
      { slot: 1, name: "Shackle", empty: false },
      { slot: 2, name: "Highlord's Gaze", empty: false },
      { slot: 3, name: "", empty: true },
      { slot: 4, name: "", empty: true },
      { slot: 5, name: "", empty: true },
    ]);
  });

  it("validates game options reply shape", () => {
    expect(tidyOptions({ lagKiller: true, walkSpeed: 8 })).toEqual({
      lagKiller: true,
      walkSpeed: 8,
    });
    expect(() => tidyOptions(null)).toThrow("the answer has no options");
    expect(() => tidyOptions([])).toThrow("the answer has no options");
  });

  it("detects jump vs join mode and default pad", () => {
    expect(isJumpMode("", "battleon-1234", false)).toBe(true);
    expect(isJumpMode("battleon", "battleon-1234", false)).toBe(true);
    expect(isJumpMode("BATTLEON-9999", "battleon-1234", false)).toBe(true);
    expect(isJumpMode("yulgar-1", "battleon-1234", false)).toBe(false);
    // While a join is in flight, stay in join mode even if the map input matches.
    expect(isJumpMode("battleon", "battleon-1234", true)).toBe(false);

    expect(defaultPad("Enter", null, true)).toBe("Spawn");
    expect(defaultPad("r2", null, true)).toBe("Left");
    expect(defaultPad("", null, false)).toBe("Spawn");
    expect(defaultPad("", null, true)).toBe("Left");
    expect(defaultPad("Enter", "Right", true)).toBe("Right");
  });

  it("validates and clamps numeric game options strictly", () => {
    const walkSpeed = { label: "Walk Speed", min: 1, max: 100 };
    expect(parseNumberOption(walkSpeed, "16")).toEqual({
      ok: true,
      value: 16,
      note: "",
    });
    expect(parseNumberOption(walkSpeed, "500")).toEqual({
      ok: true,
      value: 100,
      note: "Walk Speed must be between 1 and 100 — set to 100.",
    });
    expect(parseNumberOption(walkSpeed, "0")).toEqual({
      ok: true,
      value: 1,
      note: "Walk Speed must be between 1 and 100 — set to 1.",
    });
    expect(parseNumberOption(walkSpeed, "-5")).toEqual({
      ok: true,
      value: 1,
      note: "Walk Speed must be between 1 and 100 — set to 1.",
    });
    expect(parseNumberOption(walkSpeed, "12.5")).toEqual({
      ok: false,
      error: "Walk Speed must be a whole number between 1 and 100.",
    });
    expect(parseNumberOption(walkSpeed, "999999999999999999999")).toEqual({
      ok: false,
      error: "Walk Speed must be a whole number between 1 and 100.",
    });
    expect(parseNumberOption(walkSpeed, "abc")).toEqual({
      ok: false,
      error: "Walk Speed must be a whole number between 1 and 100.",
    });
  });

  it("validates raw packet kinds and gates raw packets on hub and remote capabilities", () => {
    expect(isValidRawKind("server", "String")).toBe(true);
    expect(isValidRawKind("server", "json")).toBe(false);
    expect(isValidRawKind("client", "json")).toBe(true);
    expect(isValidRawKind("client", "Xt")).toBe(false);

    const hubOn: Capabilities = {
      commands: true,
      features: [],
      allowRawPackets: true,
    };
    const hubOff: Capabilities = {
      commands: true,
      features: [],
      allowRawPackets: false,
    };
    const localBot: BotEntry = {
      id: "tab:1",
      label: "Tab 1",
      kind: "tab",
      online: true,
    };
    const remoteAllowed: BotEntry = {
      ...localBot,
      id: "vps:1",
      machine: "vps-1",
      capabilities: hubOn,
    };
    const remoteDenied: BotEntry = {
      ...localBot,
      id: "vps:2",
      machine: "vps-2",
      capabilities: hubOff,
    };
    expect(canRawPackets(localBot, hubOn)).toBe(true);
    expect(canRawPackets(localBot, hubOff)).toBe(false);
    expect(canRawPackets(remoteAllowed, hubOn)).toBe(true);
    expect(canRawPackets(remoteDenied, hubOn)).toBe(false);
    expect(canRawPackets(remoteAllowed, hubOff)).toBe(false);
  });

  it("loads, deduplicates, bounds, and persists raw packet history safely", () => {
    const bag = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => bag.get(k) ?? null,
      setItem: (k: string, v: string) => bag.set(k, v),
      removeItem: (k: string) => bag.delete(k),
    });

    // Corrupt JSON returns empty array.
    bag.set(PACKET_HISTORY_KEY, "{not-json");
    expect(loadPacketHistory()).toEqual([]);

    // Filters invalid targets/kinds, deduplicates entries, and caps at MAX_PACKET_HISTORY.
    const rawEntries = [
      null,
      { target: "bogus", kind: "String", packet: "x" },
      { target: "server", kind: "json", packet: "wrong-kind" },
      { target: "server", kind: "String", packet: "%xt%dup%" },
      { target: "server", kind: "String", packet: "%xt%dup%" },
      ...Array.from({ length: MAX_PACKET_HISTORY + 2 }, (_, i) => ({
        target: "client",
        kind: "json",
        packet: `{"n":${i}}`,
      })),
    ];
    bag.set(PACKET_HISTORY_KEY, JSON.stringify(rawEntries));
    const loaded = loadPacketHistory();
    expect(loaded).toHaveLength(MAX_PACKET_HISTORY);
    expect(loaded[0]).toEqual({
      target: "server",
      kind: "String",
      packet: "%xt%dup%",
    });
    expect(loaded.filter((x) => x.packet === "%xt%dup%")).toHaveLength(1);

    savePacketHistory([]);
    expect(bag.has(PACKET_HISTORY_KEY)).toBe(false);
    savePacketHistory(loaded.slice(0, 2));
    expect(loadPacketHistory()).toEqual(loaded.slice(0, 2));

    let history: RawPacketHistoryItem[] = [];
    for (let i = 0; i < MAX_PACKET_HISTORY + 3; i++) {
      history = recordPacketHistory(history, {
        target: "server",
        kind: "String",
        packet: `%xt%zm%cmd%${i}%`,
      });
    }
    expect(history).toHaveLength(MAX_PACKET_HISTORY);
    expect(history[0].packet).toBe(`%xt%zm%cmd%${MAX_PACKET_HISTORY + 2}%`);

    history = recordPacketHistory(history, {
      target: "server",
      kind: "String",
      packet: "%xt%zm%cmd%5%",
    });
    expect(history).toHaveLength(MAX_PACKET_HISTORY);
    expect(history[0].packet).toBe("%xt%zm%cmd%5%");
    expect(history.filter((x) => x.packet === "%xt%zm%cmd%5%")).toHaveLength(1);
  });

  it("formats sentences and compares text case-insensitively", () => {
    expect(sentence("not ready")).toBe("not ready.");
    expect(sentence("Already done!")).toBe("Already done!");
    expect(sameText("  Enter ", "enter")).toBe(true);
    expect(sameText("r1", "r2")).toBe(false);
  });
});
