import { describe, expect, it } from "vitest";
import {
  decodeSegment,
  formatPlace,
  parseHash,
} from "../src/lib/router.svelte";

describe("hash router parsing and formatting", () => {
  it("parses fleet routes and falls back to bots on unknown hashes", () => {
    expect(parseHash("")).toEqual({
      linkedKey: null,
      place: { page: "bots" },
    });
    expect(parseHash("#/")).toEqual({
      linkedKey: null,
      place: { page: "bots" },
    });
    expect(parseHash("#/launch")).toEqual({
      linkedKey: null,
      place: { page: "launch" },
    });
    expect(parseHash("#/queue")).toEqual({
      linkedKey: null,
      place: { page: "queue" },
    });
    expect(parseHash("#/butler")).toEqual({
      linkedKey: null,
      place: { page: "butler" },
    });
    expect(parseHash("#/machines")).toEqual({
      linkedKey: null,
      place: { page: "machines" },
    });
    expect(parseHash("#/unknown")).toEqual({
      linkedKey: null,
      place: { page: "bots" },
    });
  });

  it("parses bot routes with URL-encoded IDs and defaults invalid sections to overview", () => {
    expect(parseHash("#/bot/remote%3Avps%201%3Atab%3A0/vault")).toEqual({
      linkedKey: null,
      place: { page: "bot", id: "remote:vps 1:tab:0", section: "vault" },
    });
    expect(parseHash("#/bot/tab%3A0/not-a-section")).toEqual({
      linkedKey: null,
      place: { page: "bot", id: "tab:0", section: "overview" },
    });
    expect(parseHash("#/bot/tab%3A0")).toEqual({
      linkedKey: null,
      place: { page: "bot", id: "tab:0", section: "overview" },
    });
  });

  it("extracts #key= pairing fragments without leaving the key in place", () => {
    expect(parseHash("#key=abc%2B123&extra=1")).toEqual({
      linkedKey: "abc+123",
      place: { page: "bots" },
    });
  });

  it("handles malformed percent-encoding gracefully", () => {
    expect(decodeSegment("%E0%A4%A")).toBe("%E0%A4%A");
  });

  it("round-trips places through formatPlace", () => {
    expect(formatPlace({ page: "bots" })).toBe("#/");
    expect(formatPlace({ page: "machines" })).toBe("#/machines");
    expect(
      formatPlace({ page: "bot", id: "remote:vps 1:tab:0", section: "log" }),
    ).toBe("#/bot/remote%3Avps%201%3Atab%3A0/log");
  });
});
