import { describe, expect, it } from "vitest";
import {
  cleanScriptText,
  folderLabel,
  formatBytes,
  isScriptLoadedOnBot,
  normalizeScriptRow,
  scriptLoadRoute,
  scriptStatusNote,
  scriptTitle,
} from "../src/lib/pickerHelpers";
import type { BotEntry } from "../src/lib/types";

describe("pickerHelpers", () => {
  it("cleans literal null strings and normalizes script rows", () => {
    expect(cleanScriptText("null")).toBe("");
    expect(cleanScriptText(" NULL ")).toBe("");
    expect(cleanScriptText("  Gold Farm  ")).toBe("Gold Farm");
    expect(normalizeScriptRow(null)).toBeNull();
    expect(normalizeScriptRow("bad")).toBeNull();
    expect(normalizeScriptRow({ name: "missing path" })).toBeNull();

    const row = normalizeScriptRow({
      path: "farm/GoldFarm.ts",
      name: "null",
      description: "  Farms gold  ",
      status: "up_to_date",
      size: 2048,
      updated: "2026-11-14T02:16:26Z",
    });
    expect(row).not.toBeNull();
    expect(row?.name).toBe("");
    expect(scriptTitle(row!)).toBe("GoldFarm");
    expect(row?.description).toBe("Farms gold");
    expect(row?.updated).toBe(Date.parse("2026-11-14T02:16:26Z"));

    const nonFinite = normalizeScriptRow({
      path: "farm/BadSize.ts",
      size: Number.NaN,
      updated: "not-a-date",
    });
    expect(nonFinite?.size).toBe(0);
    expect(nonFinite?.updated).toBe(0);
  });

  it("detects currently loaded script across slash styles", () => {
    const bot = {
      id: "tab:0",
      label: "Tab 1",
      kind: "tab",
      online: true,
      snapshot: {
        script: {
          path: "C:\\Users\\demo\\Turu\\scripts\\farm\\GoldFarm.ts",
          status: "[Running]",
          running: true,
        },
      },
    } as unknown as BotEntry;

    expect(isScriptLoadedOnBot("farm/GoldFarm.ts", bot)).toBe(true);
    expect(isScriptLoadedOnBot("farm/Other.ts", bot)).toBe(false);
  });

  it("builds load/start routes and status notes", () => {
    expect(scriptLoadRoute("load", "farm/Gold Farm.ts", false)).toBe(
      "/script/load?path=farm%2FGold%20Farm.ts&download=1",
    );
    expect(scriptLoadRoute("load", "farm/GoldFarm.ts", true)).toBe(
      "/script/load?path=farm%2FGoldFarm.ts&download=1&stop=1",
    );
    expect(scriptLoadRoute("start", "farm/GoldFarm.ts", false)).toBe(
      "/script/start",
    );
    expect(scriptLoadRoute("start", "farm/GoldFarm.ts", true)).toBe(
      "/script/start?stop=1",
    );

    expect(scriptStatusNote("not_downloaded", 1, false, "Study PC")).toBe(
      "Will download this script and 1 required file to Study PC.",
    );
    expect(scriptStatusNote("not_downloaded", 3, false, "Study PC")).toBe(
      "Will download this script and 3 required files to Study PC.",
    );
    expect(scriptStatusNote("not_downloaded", 0, true, "Study PC")).toBe(
      "Will download this script to each machine.",
    );
    expect(scriptStatusNote("outdated", 0, false, "Study PC")).toBe(
      "Will download the latest version before loading.",
    );
    expect(scriptStatusNote("modified", 0, false, "Study PC")).toBe(
      "Edited locally — loading will keep your local changes.",
    );
    expect(scriptStatusNote("local", 0, false, "Study PC")).toBe(
      "Local script (not from the repository).",
    );
    expect(scriptStatusNote("local", 0, true, "Study PC")).toContain(
      "Only exists on Study PC",
    );
    expect(scriptStatusNote("removed", 0, false, "Study PC")).toBe(
      "No longer in the repository, but your downloaded copy can still be loaded.",
    );
    expect(scriptStatusNote("up_to_date", 0, false, "Study PC")).toBe("");
    expect(folderLabel("nation")).toBe("Nation");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(2048)).toBe("2 KB");
  });
});
