import { describe, expect, it } from "vitest";
import {
  buildOptionsPayload,
  optionKey,
  parseOptionKey,
  parseWholeInt,
  plainLabel,
  scriptFileName,
  shouldConfigureOptions,
  tidyScriptOptions,
} from "../src/lib/scriptOptions";

describe("scriptOptions helpers", () => {
  it("parses whole integers strictly within safe integer bounds", () => {
    expect(parseWholeInt("42")).toBe(42);
    expect(parseWholeInt(" -7 ")).toBe(-7);
    expect(parseWholeInt(0)).toBe(0);
    expect(parseWholeInt("3.14")).toBeNull();
    expect(parseWholeInt("12abc")).toBeNull();
    expect(parseWholeInt("")).toBeNull();
    expect(parseWholeInt("999999999999999999999")).toBeNull();
  });

  it("tidies malformed script options replies and deduplicates keys safely", () => {
    expect(tidyScriptOptions(null)).toEqual({
      script: null,
      options: "none",
      file: null,
      storage: null,
      saved: undefined,
      dontPreconfigure: false,
      categories: [],
    });

    const cleaned = tidyScriptOptions({
      script: "nation/Farm.ts",
      options: "defaults",
      file: "options/Farm.cfg",
      categories: [
        null,
        {
          name: "Options",
          options: [
            null,
            {
              name: "count",
              kind: "int",
              value: 10,
              default: 5,
            },
            {
              name: "count",
              kind: "int",
              value: 99,
            },
            {
              name: "mode",
              kind: "choice",
              value: "A",
              choices: ["A", "B", "A", 42],
            },
            { kind: "bool", value: true },
          ],
        },
        {
          // Missing name defaults to "Options", which collides with the first category and is dropped.
          options: [{ name: "dupCat", kind: "bool", value: false }],
        },
      ],
    });
    expect(cleaned.script).toBe("nation/Farm.ts");
    expect(cleaned.categories).toHaveLength(1);
    expect(cleaned.categories[0].options).toHaveLength(2);
    expect(cleaned.categories[0].options[0]).toMatchObject({
      name: "count",
      value: 10,
    });
    expect(cleaned.categories[0].options[1].choices).toEqual(["A", "B"]);
  });

  it("matches desktop/Android pre-start configuration rules", () => {
    expect(shouldConfigureOptions(null)).toBe(false);
    expect(
      shouldConfigureOptions({
        options: "none",
        categories: [{ name: "Options", options: [{ name: "a", kind: "bool", value: false }] }],
      }),
    ).toBe(false);
    expect(
      shouldConfigureOptions({
        options: "defaults",
        categories: [{ name: "Options", options: [] }],
      }),
    ).toBe(false);
    expect(
      shouldConfigureOptions({
        options: "defaults",
        dontPreconfigure: false,
        categories: [{ name: "Options", options: [{ name: "a", kind: "bool", value: false }] }],
      }),
    ).toBe(true);
    // dontPreconfigure with no SkipOption -> skip dialog
    expect(
      shouldConfigureOptions({
        options: "saved",
        dontPreconfigure: true,
        categories: [{ name: "Options", options: [{ name: "a", kind: "bool", value: false }] }],
      }),
    ).toBe(false);
    // dontPreconfigure with CoreBots SkipOption = false -> still prompt
    expect(
      shouldConfigureOptions({
        options: "saved",
        dontPreconfigure: true,
        categories: [
          {
            name: "Options",
            options: [{ name: "SkipOption", kind: "bool", value: false }],
          },
        ],
      }),
    ).toBe(true);
    // dontPreconfigure with CoreBots SkipOption = true -> skip dialog
    expect(
      shouldConfigureOptions({
        options: "saved",
        dontPreconfigure: true,
        categories: [
          {
            name: "Options",
            options: [{ name: "SkipOption", kind: "bool", value: true }],
          },
        ],
      }),
    ).toBe(false);
  });

  it("serializes flat Options and nested groups while blocking prototype pollution and collisions", () => {
    const edits = new Map<string, unknown>([
      [optionKey("Options", "maxUni"), 13],
      [optionKey("Options", "Misc"), 10],
      [optionKey("Misc", "flag"), true],
      [optionKey("Extra_Group", "sellMems"), false],
      [optionKey("__proto__", "polluted"), true],
      [optionKey("Options", "constructor"), "bad"],
      [optionKey("Extra_Group", "prototype"), "bad"],
    ]);
    const payload = buildOptionsPayload(edits);
    expect(Object.getPrototypeOf(payload)).toBeNull();
    expect(JSON.parse(JSON.stringify(payload))).toEqual({
      maxUni: 13,
      Misc: { flag: true },
      Extra_Group: { sellMems: false },
    });
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
  });

  it("formats labels, filenames, and keys", () => {
    expect(plainLabel("Dark_Crystal_Shard")).toBe("Dark Crystal Shard");
    expect(scriptFileName("nation\\various\\Farm.ts")).toBe("Farm.ts");
    expect(parseOptionKey(optionKey("Options", "x"))).toEqual(["Options", "x"]);
    expect(parseOptionKey("not-json")).toBeNull();
  });
});
