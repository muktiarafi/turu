import { describe, expect, it } from "vitest";
import {
  botsInSavedGroup,
  butlerCandidates,
  fileNameOf,
  filterSavedAccounts,
  launchModeLabel,
  processLabelInfo,
  queueMemberTone,
  queueStepTone,
  tidyArmyQueue,
  tidyButlerReply,
  tidyHostAccounts,
  tidyLaunchReply,
} from "../src/lib/fleetViews";
import type { BotEntry, Capabilities } from "../src/lib/types";

const FULL_CAPS: Capabilities = {
  commands: true,
  features: ["butler", "script", "vault", "chat"],
};

function makeBot(overrides: Partial<BotEntry>): BotEntry {
  return {
    id: "tab:1",
    label: "Tab 1",
    kind: "tab",
    online: true,
    snapshot: {
      name: "Questwalker",
      state: "playing",
      map: "battleon-1",
      cell: "Enter",
      pad: "Spawn",
      level: 100,
      hp: { cur: 3000, max: 3000 },
      mp: { cur: 100, max: 100 },
      gold: 0,
      coins: 0,
      xp: 0,
      inventory: { used: 10, slots: 50 },
      stats: { kills: 0, drops: 0, questsCompleted: 0, deaths: 0, relogins: 0 },
      script: { status: "[Idle]", running: false },
      sampledAt: 1000,
    },
    ...overrides,
  };
}

describe("Launch helpers", () => {
  it("normalizes host accounts, deduplicates users/groups/members, and filters", () => {
    const reply = tidyHostAccounts({
      available: true,
      server: "Twig",
      mode: "tab",
      autoStart: true,
      script: "GoldFarm.ts",
      accounts: [
        {
          username: "Questwalker",
          displayName: "Main Hero",
          label: "Main Hero",
          tags: ["Main"],
          groups: ["Farm"],
          online: true,
        },
        {
          username: "questwalker",
          label: "Duplicate",
          online: false,
        },
        {
          username: "Miravane",
          displayName: "",
          tags: ["Support"],
          groups: ["Ultras"],
          online: false,
        },
      ],
      groups: [
        {
          name: "Farm",
          accounts: ["Questwalker", "questwalker", " ", "Miravane"],
          onlineCount: null,
          totalCount: null,
        },
        { name: "farm", accounts: ["Dup"] },
      ],
    });

    expect(reply.available).toBe(true);
    expect(reply.accounts).toHaveLength(2);
    expect(reply.accounts[1].label).toBe("Miravane");
    expect(reply.groups).toHaveLength(1);
    expect(reply.groups[0].accounts).toEqual(["Questwalker", "Miravane"]);
    expect(reply.groups[0].onlineCount).toBe(0);
    expect(reply.groups[0].totalCount).toBe(2);
    expect(launchModeLabel("tab")).toBe("In a tab");
    expect(launchModeLabel("toString")).toBe("toString");

    expect(filterSavedAccounts(reply.accounts, "support")).toHaveLength(1);
    expect(filterSavedAccounts(reply.accounts, "main hero")).toHaveLength(1);
    expect(filterSavedAccounts(reply.accounts, "ultras")).toHaveLength(1);
    expect(filterSavedAccounts(reply.accounts, "missing")).toHaveLength(0);

    const bots = [
      makeBot({ id: "tab:1", label: "Main Hero" }),
      makeBot({
        id: "army:m",
        label: "Miravane",
        snapshot: {
          ...makeBot({}).snapshot!,
          name: "Miravane",
        },
      }),
    ];
    expect(
      botsInSavedGroup(reply.groups[0], reply.accounts, bots).map((b) => b.id),
    ).toEqual(["tab:1", "army:m"]);
  });

  it("defensively normalizes malformed launch replies", () => {
    expect(
      tidyLaunchReply({
        launched: ["Questwalker", 123],
        skipped: null,
        failed: [null, "bad", { username: "Miravane", error: "No password" }, {}],
      }),
    ).toEqual({
      launched: ["Questwalker"],
      skipped: [],
      failed: [
        { username: "Miravane", error: "No password" },
        { username: "", error: "Launch failed." },
      ],
    });
  });
});

describe("Army Queue helpers", () => {
  it("normalizes queue payload, clamps progress, handles null/NaN, and resolves tones safely", () => {
    const empty = tidyArmyQueue(null);
    expect(empty.available).toBe(true);
    expect(empty.config.steps).toEqual([]);
    expect(empty.status.progress).toBe(0);

    const q = tidyArmyQueue({
      available: true,
      config: {
        name: "Daily Ultras",
        delayBetweenStepsSeconds: 5,
        delayBetweenLaunchesSeconds: 3,
        timeoutMinutes: 30,
        steps: [
          {
            name: "Squad 1",
            scriptPath: "nation/Emblem.ts",
            status: "Running",
            accounts: [
              { username: "Questwalker", status: "Running" },
              {
                username: "Miravane",
                scriptPath: "farm/GoldFarm.ts",
                status: "Launching...",
              },
            ],
          },
        ],
      },
      presets: ["Daily Ultras", "Daily Ultras", "Nation Farm"],
      status: {
        running: true,
        paused: false,
        canPause: true,
        canResume: false,
        text: "Running...",
        activeStep: 1,
        progress: 140,
      },
    });

    expect(q.presets).toEqual(["Daily Ultras", "Nation Farm"]);
    expect(q.status.progress).toBe(100);
    expect(q.config.steps[0].accounts[0].scriptLabel).toBe(
      "(Uses Squad Script)",
    );
    expect(q.config.steps[0].accounts[1].scriptLabel).toBe("GoldFarm.ts");
    expect(
      tidyArmyQueue({ status: { progress: Number.NaN } }).status.progress,
    ).toBe(0);
    expect(tidyArmyQueue({ status: { progress: null } }).status.progress).toBe(
      0,
    );
    expect(fileNameOf("nation\\Emblem.ts")).toBe("Emblem.ts");
    expect(queueStepTone("Running")).toBe("ok");
    expect(queueStepTone("toString")).toBe("off");
    expect(queueMemberTone("Launch Failed")).toBe("bad");
    expect(queueMemberTone("constructor")).toBe("off");
  });
});

describe("Butler helpers", () => {
  it("sorts butler candidates with logged-in tabs first and deduplicates accounts and followers", () => {
    const loggedOutTab = makeBot({
      id: "tab:1",
      snapshot: { ...makeBot({}).snapshot!, state: "loggedOut" },
    });
    const armyInGame = makeBot({ id: "army:1", kind: "army" });
    const tabInGame = makeBot({ id: "tab:2", kind: "tab" });
    const offlineTab = makeBot({ id: "tab:3", online: false });
    const oldRemote = makeBot({
      id: "vps:tab:1",
      machine: "vps-1",
      capabilities: { commands: true, features: ["script"] },
    });

    const list = butlerCandidates(
      [loggedOutTab, armyInGame, tabInGame, offlineTab, oldRemote],
      FULL_CAPS,
    );
    expect(list.map((b) => b.id)).toEqual(["tab:2", "army:1", "tab:1"]);

    const reply = tidyButlerReply({
      enabled: true,
      username: "Questwalker",
      server: "Twig",
      following: { master: "Miravane", summoned: true, parked: false },
      followers: ["Duskwarden", "duskwarden", "  "],
      accounts: [
        {
          username: "Duskwarden",
          server: "Twig",
          map: "battleon-1",
          cell: "Enter",
          summoned: true,
        },
        { username: "duskwarden", summoned: false },
      ],
    });
    expect(reply.following).toEqual({
      master: "Miravane",
      summoned: true,
      parked: false,
    });
    expect(reply.followers).toEqual(["Duskwarden"]);
    expect(reply.accounts).toHaveLength(1);
    expect(reply.accounts[0].summoned).toBe(true);

    const emptyMaster = tidyButlerReply({
      enabled: true,
      following: { master: "", summoned: false, parked: false },
    });
    expect(emptyMaster.following).toBeNull();
  });
});

describe("Machines process label helper", () => {
  it("formats local, remote, and army processes with streamer-safe metadata and excludes offline tabs", () => {
    const bots = [
      makeBot({ id: "tab:1", kind: "tab" }),
      makeBot({
        id: "tab:9",
        kind: "tab",
        online: false,
        snapshot: { ...makeBot({}).snapshot!, name: "OfflineTab" },
      }),
      makeBot({
        id: "vps-1:tab:2",
        kind: "remote",
        machine: "vps-1",
        snapshot: { ...makeBot({}).snapshot!, name: "Miravane" },
      }),
      makeBot({
        id: "vps-1:army:ash",
        kind: "remote",
        machine: "vps-1",
        snapshot: { ...makeBot({}).snapshot!, name: "Ashenfold" },
      }),
    ];

    expect(
      processLabelInfo({ id: null, rss: 100, peakRss: 100 }, bots),
    ).toEqual({
      title: "Turu (this monitor)",
      privTitle: false,
      runners: ["Questwalker"],
    });

    expect(
      processLabelInfo(
        { id: "vps-1:", machine: "vps-1", rss: 100, peakRss: 100 },
        bots,
      ),
    ).toEqual({
      title: "Turu on vps-1",
      privTitle: false,
      runners: ["Miravane"],
    });

    expect(
      processLabelInfo(
        { id: "vps-1:army:ash", label: "Ashenfold", rss: 100, peakRss: 100 },
        bots,
      ),
    ).toEqual({
      title: "Ashenfold",
      privTitle: true,
      runners: [],
    });
  });
});
