import { describe, expect, it } from "vitest";
import { brief, clock, plural, span, splitMapRoom } from "../src/lib/format";

describe("formatting helpers", () => {
  it("formats elapsed clocks and handles null/negative values", () => {
    expect(clock(null)).toBe("–");
    expect(clock(0)).toBe("0:00:00");
    expect(clock(65)).toBe("0:01:05");
    expect(clock(3661)).toBe("1:01:01");
    expect(clock(-5)).toBe("0:00:00");
  });

  it("formats human duration spans across minutes, hours, and days", () => {
    expect(span(30_000)).toBe("under a minute");
    expect(span(24 * 60_000)).toBe("24 min");
    expect(span(180 * 60_000)).toBe("3 h");
    expect(span(3 * 24 * 60 * 60_000)).toBe("3 d");
  });

  it("pluralizes counts, compacts large numbers, and splits map room numbers", () => {
    expect(plural(1, "bot")).toBe("1 bot");
    expect(plural(3, "bot")).toBe("3 bots");
    expect(plural(0, "kill")).toBe("0 kills");
    expect(brief(2_300_000)).toMatch(/2\.3\s?M/i);
    expect(splitMapRoom("yulgar-9999")).toEqual({
      base: "yulgar",
      room: "-9999",
    });
    expect(splitMapRoom("shadowbattleon")).toEqual({
      base: "shadowbattleon",
      room: "",
    });
    expect(splitMapRoom("")).toEqual({ base: "–", room: "" });
  });
});
