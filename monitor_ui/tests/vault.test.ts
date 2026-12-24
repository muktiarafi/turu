import { describe, expect, it } from "vitest";
import {
  aggregateBulkLoadouts,
  bankAge,
  capSentence,
  enhLabel,
  filterAndSortItems,
  formatDepositAcMiscReport,
  formatDropReport,
  formatEquipReport,
  formatMoveReport,
  formatNamesList,
  formatSinglePickupReport,
  itemAbout,
  itemAmount,
  missingLoadoutItems,
  notAllEquipReport,
  tidyBagReply,
  tidyBankCached,
  tidyBankLoaded,
  tidyDrops,
  tidyLoadouts,
  tidyQuestLookup,
  tidyQuests,
  vaultChangesForRoute,
  vaultReadKey,
  type BulkLoadoutRead,
} from "../src/lib/vault";
import type { Snapshot, VaultItem, VaultSortOrder } from "../src/lib/types";

const sampleItems: VaultItem[] = [
  {
    id: 1001,
    name: "Void Highlord",
    category: "Class",
    slot: "class",
    quantity: 1,
    max: 1,
    level: 100,
    enhancement: "Dauntless",
    equipped: true,
    ac: true,
  },
  {
    id: 1002,
    name: "Necrotic Sword of Doom",
    category: "Sword",
    slot: "weapon",
    quantity: 1,
    max: 1,
    level: 100,
    enhancement: "Valiance",
    equipped: false,
    ac: true,
  },
  {
    id: 2001,
    name: "Dark Crystal Shard",
    category: "Misc",
    slot: "",
    quantity: 45,
    max: 1000,
    level: 0,
    enhancement: "",
    equipped: false,
    ac: false,
  },
  {
    id: 2002,
    name: "Helm of Awe",
    category: "Helm",
    slot: "helm",
    quantity: 1,
    max: 1,
    level: 85,
    enhancement: "",
    equipped: false,
    ac: false,
  },
];

describe("vault helpers", () => {
  it("formats enhancement labels, item descriptions, amounts, and name lists", () => {
    expect(enhLabel(sampleItems[0])).toBe("Lv 100 Dauntless");
    expect(enhLabel(sampleItems[3])).toBe("Lv 85");
    expect(enhLabel(sampleItems[2])).toBe("");
    expect(
      enhLabel({ slot: "weapon", level: 0, enhancement: "Ravenous" }),
    ).toBe("Ravenous");

    expect(itemAbout(sampleItems[0])).toBe("Class · Lv 100 Dauntless · AC");
    expect(itemAbout(sampleItems[2])).toBe("Misc");
    expect(itemAmount(sampleItems[0])).toBe("");
    expect(itemAmount(sampleItems[2])).toBe("45 / 1,000");
    expect(itemAmount({ quantity: 5, max: 1 })).toBe("5");

    expect(formatNamesList(["A", "B", "C"], 2)).toBe("A, B and 1 more");
    expect(formatNamesList(["A", "B"], 2)).toBe("A, B");
  });

  it("filters and sorts items across categories, search terms, IDs, sort orders, and guards prototype keys", () => {
    expect(
      filterAndSortItems(sampleItems, { q: "", kind: "class", order: "name" }).map(
        (i) => i.id,
      ),
    ).toEqual([1001]);

    expect(
      filterAndSortItems(sampleItems, { q: "", kind: "misc", order: "name" }).map(
        (i) => i.id,
      ),
    ).toEqual([2001]);

    expect(
      filterAndSortItems(sampleItems, { q: "", kind: "ac", order: "name" }).map(
        (i) => i.id,
      ),
    ).toEqual([1002, 1001]);

    expect(
      filterAndSortItems(sampleItems, {
        q: "",
        kind: "equipped",
        order: "name",
      }).map((i) => i.id),
    ).toEqual([1001]);

    expect(
      filterAndSortItems(sampleItems, {
        q: "dauntless",
        kind: "all",
        order: "name",
      }).map((i) => i.id),
    ).toEqual([1001]);

    expect(
      filterAndSortItems(sampleItems, {
        q: "2001",
        kind: "all",
        order: "name",
      }).map((i) => i.id),
    ).toEqual([2001]);

    expect(
      filterAndSortItems(sampleItems, {
        q: "",
        kind: "all",
        order: "amount",
      }).map((i) => i.id),
    ).toEqual([2001, 2002, 1002, 1001]);

    expect(
      filterAndSortItems(sampleItems, {
        q: "",
        kind: "all",
        order: "level",
      }).map((i) => i.id),
    ).toEqual([1002, 1001, 2002, 2001]);

    expect(
      filterAndSortItems(sampleItems, {
        q: "",
        kind: "all",
        order: "type",
      }).map((i) => i.id),
    ).toEqual([1001, 2002, 2001, 1002]);

    // Prototype key falls back cleanly to "name" instead of resolving Object.prototype.toString.
    expect(
      filterAndSortItems(sampleItems, {
        q: "",
        kind: "all",
        order: "toString" as VaultSortOrder,
      }).map((i) => i.id),
    ).toEqual([2001, 2002, 1002, 1001]);
  });

  it("tidies and deduplicates bag, bank, loadouts, drops, quests, and quest lookup replies", () => {
    const bag = tidyBagReply({
      inventory: {
        items: [
          { id: 10, name: "Blade", slot: "Weapon", ac: true, quantity: 1 },
          { id: 10, name: "Blade Duplicate", slot: "Weapon" },
          { name: "Missing Id", slot: "Weapon" },
          { id: 0, name: "Zero Id" },
        ],
      },
    });
    expect(bag).toHaveLength(1);
    expect(bag[0]).toMatchObject({ id: 10, name: "Blade", slot: "weapon", ac: true });

    const loaded = tidyBankLoaded({
      loaded: true,
      asOf: 1_000_000,
      used: 12,
      slots: 50,
      items: [
        { id: 11, name: "Cape", slot: "Cape" },
        { id: 11, name: "Cape Dup", slot: "Cape" },
      ],
    });
    expect(loaded).toMatchObject({ loaded: true, used: 12, slots: 50 });
    expect(loaded.items).toHaveLength(1);

    const cached = tidyBankCached({
      bankAsOf: 900_000,
      items: [
        { id: 12, name: "In Bag", where: "inventory", slot: "armor" },
        { id: 13, name: "In Bank", where: "bank", slot: "armor", quantity: 0 },
        { id: 13, name: "In Bank Dup", where: "bank", slot: "armor" },
      ],
    });
    expect(cached.loaded).toBe(false);
    expect(cached.items).toHaveLength(1);
    expect(cached.items[0]).toMatchObject({ id: 13, quantity: 1 });

    const loadouts = tidyLoadouts({
      problems: ["missing file"],
      loadouts: [
        {
          id: "acct:Solo",
          name: "Solo",
          source: "account",
          worn: false,
          items: [
            { name: "VHL", place: "equipped" },
            { name: "NSoD", place: "missing" },
          ],
        },
        { id: "acct:Solo", name: "Dup", source: "account" },
        { id: "", name: "Blank Id", source: "account" },
      ],
    });
    expect(loadouts.problems).toEqual(["missing file"]);
    expect(loadouts.list).toHaveLength(1);
    expect(missingLoadoutItems(loadouts.list[0])).toEqual(["NSoD"]);

    const drops = tidyDrops(
      {
        items: [
          { id: 1, name: "Tainted Gem", quantity: 3, maxStack: 1000 },
          { id: 1, name: "Tainted Gem Dup" },
          { name: "No ID" },
        ],
        refused: [1, null, "bad", 0],
        running: true,
        names: ["Tainted Gem"],
        rejectElse: true,
      },
      {
        temp: {
          items: [
            { id: 2, name: "Bone Dust", quantity: 5 },
            { id: 2, name: "Bone Dust Dup" },
          ],
        },
      },
    );
    expect(drops.items).toHaveLength(1);
    expect(drops.refused.has(1)).toBe(true);
    expect(drops.refused.has(0)).toBe(false);
    expect(drops.takes).toEqual(["Tainted Gem"]);
    expect(drops.rest).toBe(true);
    expect(drops.temp).toHaveLength(1);

    const quests = tidyQuests({
      quests: [
        {
          id: 869,
          name: "Supplies to Spin the Wheel",
          completable: true,
          requirements: [{ name: "Escherion's Helm", quantity: 1, have: 1, temp: false }],
          rewards: [
            { id: 101, name: "Uni 13" },
            { id: 101, name: "Uni 13 Dup" },
            { id: 102, name: "Dark Crystal Shard" },
            { id: 0, name: "Bad Reward" },
          ],
        },
        { id: 869, name: "Duplicate Quest" },
        { name: "No ID Quest" },
      ],
      registered: [869, 999, 999, null, "bad"],
    });
    expect(quests.list).toHaveLength(1);
    expect(quests.list[0].ready).toBe(true);
    expect(quests.list[0].rewards).toHaveLength(2);
    expect(quests.auto).toEqual([869, 999]);

    const found = tidyQuestLookup({
      quests: [
        {
          id: 2857,
          name: "Larvae",
          level: 10,
          member: true,
          requirements: [{ name: "Mana Energy", quantity: 1 }],
        },
      ],
    });
    expect(found).toEqual({
      id: 2857,
      name: "Larvae",
      level: 10,
      member: true,
      needs: ["1 Mana Energy"],
    });
    expect(tidyQuestLookup({ quests: [] })).toBeNull();
    expect(tidyQuestLookup({ quests: [{ id: null, name: "Broken" }] })).toBeNull();
    expect(tidyQuestLookup({ quests: [{ id: 0, name: "Zero" }] })).toBeNull();
    expect(tidyQuestLookup({ quests: [{ id: "abc", name: "Bad" }] })).toBeNull();
    expect(
      tidyQuestLookup({ quests: [{ id: "2857", name: "StringId" }] }),
    ).toMatchObject({ id: 2857, name: "StringId" });
  });

  it("formats equip, move, deposit, drop, and bank age reports across success and failure branches", () => {
    expect(
      formatEquipReport(
        { equipped: ["Void Highlord"], fromBank: ["Void Highlord"] },
        "Void Highlord",
        false,
      ),
    ).toEqual({
      text: "Void Highlord equipped (withdrawn from bank).",
    });

    expect(
      formatEquipReport({ alreadyWorn: ["Void Highlord"] }, "Void Highlord", false),
    ).toEqual({
      text: "Void Highlord is already equipped.",
    });

    expect(
      formatEquipReport(
        {
          equipped: ["Void Highlord"],
          missing: ["NSoD"],
          stoppedScript: "Farm.ts",
        },
        "Solo",
        true,
      ),
    ).toEqual({
      text: "Solo was only partially equipped: NSoD (not owned). Farm.ts is stopped.",
      here: true,
      bad: true,
    });

    expect(
      formatEquipReport(
        { failed: [{ item: "NSoD", reason: "in combat" }] },
        "NSoD",
        false,
      ),
    ).toEqual({
      text: "NSoD couldn't be equipped: NSoD (in combat).",
      here: true,
      bad: true,
    });

    expect(
      notAllEquipReport({
        missing: ["A"],
        failed: [{ item: "B", reason: "in combat" }],
      }),
    ).toBe("missing: A (not owned), B (in combat)");

    expect(
      formatMoveReport("bank", { moved: true, item: "Helm" }),
    ).toEqual({ text: "Moved Helm to bank." });
    expect(
      formatMoveReport("bag", {
        moved: false,
        item: "Helm",
        message: "bag is full",
        stoppedScript: "Farm.ts",
      }),
    ).toEqual({
      text: "Bag is full. Farm.ts is stopped.",
      here: true,
      bad: true,
      of: "Helm",
    });

    expect(
      formatDepositAcMiscReport({ banked: ["Uni 13"], left: 1 }),
    ).toEqual({
      text: "Banked Uni 13. 1 item remains in your bag — click again to bank the rest.",
      here: true,
      bad: false,
    });
    expect(formatDepositAcMiscReport({ banked: [], left: 0 })).toEqual({
      text: "No AC misc items to bank.",
      here: true,
      bad: false,
    });
    expect(formatDepositAcMiscReport({ banked: [], left: 2 })).toEqual({
      text: "Couldn't bank any items. 2 items remain in your bag — click again to bank the rest.",
      here: true,
      bad: true,
    });

    expect(
      formatDropReport("picked up", {
        picked: ["Gem"],
        left: [{ item: "Sword", reason: "bag full" }],
      }),
    ).toEqual({
      text: "Picked up Gem. Not picked up: Sword (bag full).",
      here: true,
      bad: true,
    });
    expect(formatDropReport("rejected", { rejected: ["Junk"], left: [] })).toEqual({
      text: "Rejected Junk.",
      here: true,
      bad: false,
    });
    expect(formatDropReport("picked up", {})).toEqual({
      text: "No drops left.",
      here: true,
      bad: false,
    });

    expect(
      formatSinglePickupReport({
        picked: [],
        left: [{ item: "Gem", reason: "the bag is full" }],
      }),
    ).toEqual({
      text: "The bag is full.",
      here: true,
      bad: true,
      of: "Gem",
    });

    expect(bankAge(0, 1_000_000)).toBe("");
    expect(bankAge(950_000, 1_000_000)).toBe("just now");
    expect(bankAge(700_000, 1_000_000)).toBe("5 min ago");
    expect(capSentence("already worn")).toBe("Already worn.");
  });

  it("computes invalidation keys and route invalidations", () => {
    const snap = {
      inventory: { used: 12, slots: 50 },
      stats: { kills: 1, drops: 2, questsCompleted: 3, deaths: 0, relogins: 0 },
      class: "VHL",
      equipment: ["VHL", "NSoD"],
      pendingDrops: 4,
      quests: ["869"],
    } as unknown as Snapshot;

    expect(vaultReadKey("bag", snap)).toBe("12 2 3 VHL VHL,NSoD");
    expect(vaultReadKey("bank", snap)).toBe("");
    expect(vaultReadKey("sets", snap)).toBe("VHL VHL,NSoD");
    expect(vaultReadKey("drops", snap)).toBe("4 2 3");
    expect(vaultReadKey("quests", snap)).toBe("869 2 3");

    expect(vaultChangesForRoute("/loadout/save?name=x")).toEqual(["sets"]);
    expect(vaultChangesForRoute("/drops/pickup?id=1")).toEqual([
      "drops",
      "bag",
      "quests",
    ]);
    expect(vaultChangesForRoute("/quests/complete?id=1")).toEqual([
      "quests",
      "drops",
      "bag",
    ]);
    expect(vaultChangesForRoute("/equip?item=1")).toEqual([
      "bag",
      "bank",
      "sets",
    ]);
  });

  it("aggregates bulk loadouts across bots collapsing account/army names and keeping CoreBots distinct", () => {
    const bots = [{ id: "b1" }, { id: "b2" }];
    const reads = new Map<string, BulkLoadoutRead>([
      [
        "b1",
        {
          list: [
            { id: "acct:Farm", name: "Farm", source: "account", worn: false, items: [] },
            { id: "army:Farm", name: "Farm", source: "army", worn: false, items: [] },
            { id: "cbo:Solo", name: "Solo", source: "cbo", worn: false, items: [] },
          ],
        },
      ],
      [
        "b2",
        {
          list: [
            { id: "army:Farm", name: "farm", source: "army", worn: true, items: [] },
            { id: "acct:Solo", name: "Solo", source: "account", worn: false, items: [] },
          ],
        },
      ],
    ]);

    const choices = aggregateBulkLoadouts(bots, reads);
    expect(choices.map((c) => [c.label, c.of.size])).toEqual([
      ["Farm", 2],
      ["Solo", 1],
      ["Solo (CoreBots)", 1],
    ]);
    expect(choices[0].name).toBe("Farm");
    expect(choices[2].name).toBe("cbo:Solo");
  });
});
