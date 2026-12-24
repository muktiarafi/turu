import { describe, expect, it } from "vitest";
import {
  answersLate,
  appliesTo,
  can,
  goldPerHour,
  LOAD,
  LOGIN,
  placeInfo,
  readOnly,
  roomless,
  runCommands,
  sectionsOf,
  STALE_MS,
  START,
  status,
  STOP,
  trouble,
  type StatusContext,
} from "../src/lib/model";
import { splitMapRoom } from "../src/lib/format";
import type { BotEntry, Capabilities, Snapshot } from "../src/lib/types";

const NOW = 1_700_000_000_000;

function makeSnapshot(overrides: Partial<Snapshot> = {}): Snapshot {
  return {
    name: "Questwalker",
    state: "playing",
    map: "battleon-1234",
    cell: "Enter",
    pad: "Spawn",
    level: 100,
    class: "Legion Revenant",
    hp: { cur: 3000, max: 3000 },
    mp: { cur: 100, max: 100 },
    gold: 1_000_000,
    coins: 500,
    xp: 0,
    inventory: { used: 20, slots: 80 },
    stats: {
      kills: 10,
      drops: 2,
      questsCompleted: 1,
      deaths: 0,
      relogins: 0,
      runSeconds: 120,
    },
    session: { gold: 50_000, xp: 10_000, seconds: 120 },
    script: {
      name: "GoldFarm.ts",
      status: "[Running]",
      running: true,
    },
    sampledAt: NOW - 1000,
    ...overrides,
  };
}

function makeBot(overrides: Partial<BotEntry> = {}): BotEntry {
  return {
    id: "tab:0",
    label: "Tab 1",
    kind: "tab",
    online: true,
    snapshot: makeSnapshot(),
    ...overrides,
  };
}

function makeCtx(overrides: Partial<StatusContext> = {}): StatusContext {
  return {
    state: { now: NOW },
    link: "live",
    connectedForMs: 60_000,
    isMuted: () => false,
    ...overrides,
  };
}

const ALL_CAPS: Capabilities = {
  commands: true,
  features: [
    "script",
    "scriptOptions",
    "scriptLoad",
    "move",
    "goto",
    "auto",
    "fight",
    "gameOptions",
    "log",
    "vault",
    "chat",
    "scheduler",
    "butler",
    "manualHold",
  ],
};

describe("domain model predicates and status derivation", () => {
  it("computes running, paused, stalled, error, frozen, and offline statuses", () => {
    const ctx = makeCtx();
    expect(status(makeBot(), ctx)).toEqual(["Running", "ok"]);
    expect(
      status(
        makeBot({
          snapshot: makeSnapshot({
            script: { name: "GoldFarm.ts", status: "[Paused]", running: true },
          }),
        }),
        ctx,
      ),
    ).toEqual(["Paused", "warn"]);
    expect(
      status(makeBot({ stalledSince: NOW - 24 * 60_000 }), ctx),
    ).toEqual(["No gains 24 min", "warn"]);
    expect(
      status(
        makeBot({ stalledSince: NOW - 24 * 60_000 }),
        makeCtx({ isMuted: () => true }),
      ),
    ).toEqual(["Running", "ok"]);
    expect(
      status(
        makeBot({
          snapshot: makeSnapshot({
            script: { name: "GoldFarm.ts", status: "[Error]", running: false },
          }),
        }),
        ctx,
      ),
    ).toEqual(["Script error", "bad"]);
    expect(
      status(
        makeBot({ snapshot: makeSnapshot({ sampledAt: NOW - 25_000 }) }),
        ctx,
      ),
    ).toEqual(["Not responding", "bad"]);
    expect(status(makeBot({ online: false }), ctx)).toEqual(["Offline", "off"]);
  });

  it("surfaces trouble with the right recovery action", () => {
    const ctx = makeCtx();
    expect(trouble(makeBot(), ctx)).toBeNull();

    const errored = makeBot({
      snapshot: makeSnapshot({
        script: { name: "GoldFarm.ts", status: "[Error]", running: false },
      }),
    });
    const errTrouble = trouble(errored, ctx);
    expect(errTrouble?.kind).toBe("bad");
    expect(errTrouble?.open).toBe("log");
    expect(errTrouble?.command?.label).toBe("Restart");

    const loggedOut = makeBot({
      snapshot: makeSnapshot({ state: "loggedOut", relogging: false }),
    });
    const outTrouble = trouble(loggedOut, ctx);
    expect(outTrouble?.kind).toBe("bad");
    expect(outTrouble?.command).toBe(LOGIN);
  });

  it("handles capability fallback for older Turu hosts and read-only states", () => {
    const legacyRemote = makeBot({
      id: "remote:vps-1:tab:0",
      machine: "vps-1",
      capabilities: null,
    });
    expect(can(legacyRemote, "move", ALL_CAPS)).toBe(true);
    expect(can(legacyRemote, "vault", ALL_CAPS)).toBe(false);
    expect(sectionsOf(legacyRemote, ALL_CAPS).map(([id]) => id)).toEqual([
      "overview",
      "control",
      "scripts",
      "log",
    ]);

    expect(readOnly(makeBot(), false)).toContain("Allow Control");
    expect(
      readOnly(
        makeBot({
          machine: "vps-1",
          capabilities: { commands: false, features: [] },
        }),
        true,
      ),
    ).toContain("Accept Commands");
    expect(readOnly(makeBot(), true)).toBeNull();
  });

  it("computes gold/h, roomless names, placeInfo, and command applicability", () => {
    expect(goldPerHour(makeBot())).toBe(1_500_000);
    expect(roomless("battleon-9999")).toBe("battleon");
    expect(splitMapRoom("battleon-9999")).toEqual({
      base: "battleon",
      room: "-9999",
    });
    expect(splitMapRoom("battleon")).toEqual({ base: "battleon", room: "" });

    expect(
      placeInfo(
        makeBot({
          id: "army:alt1",
          label: "AltAccount",
          kind: "army",
        }),
      ),
    ).toEqual({ prefix: "Army · ", privLabel: "AltAccount" });

    const running = makeBot();
    expect(appliesTo(STOP.route, running, ALL_CAPS)).toBe(true);
    expect(appliesTo(START.route, running, ALL_CAPS)).toBe(false);
    expect(appliesTo(LOAD.route, running, ALL_CAPS)).toBe(true);
    expect(runCommands(running, ALL_CAPS).map((c) => c.route)).toEqual([
      "/script/pause",
      "/script/stop",
    ]);
  });

  it("enforces answersLate grace window and restricts it to local tabs", () => {
    const staleTab = makeBot({
      kind: "tab",
      snapshot: makeSnapshot({ sampledAt: NOW - STALE_MS - 5000 }),
    });
    // Still within initial STALE_MS grace window after connecting -> not flagged.
    expect(answersLate(staleTab, { now: NOW }, "live", STALE_MS)).toBe(false);
    // Past grace window -> flagged.
    expect(answersLate(staleTab, { now: NOW }, "live", STALE_MS + 1)).toBe(
      true,
    );
    // Non-tab entries (army/remote) are exempt from tab stale-sampling detection.
    const staleArmy = makeBot({
      kind: "army",
      snapshot: makeSnapshot({ sampledAt: NOW - STALE_MS - 5000 }),
    });
    expect(answersLate(staleArmy, { now: NOW }, "live", STALE_MS + 10_000)).toBe(
      false,
    );
  });
});
