import { describe, expect, it } from "vitest";
import {
  CONTRACTS,
  DAILY_SWITCHES,
  FEATURES,
  FEATURES_BEFORE,
  HUB_FEATURES,
  MORE_SWITCHES,
  NUMBER_OPTIONS,
  type HubFeature,
} from "../src/lib/contracts";

describe("shared Rust/UI monitor contracts", () => {
  it("lists unique switch names with non-empty labels and descriptions", () => {
    const all = [...DAILY_SWITCHES, ...MORE_SWITCHES];
    expect(DAILY_SWITCHES.length).toBe(5);
    expect(MORE_SWITCHES.length).toBe(8);
    const names = all.map((entry) => entry.name);
    expect(new Set(names).size).toBe(names.length);
    for (const entry of DAILY_SWITCHES) {
      expect(entry.label.trim().length).toBeGreaterThan(0);
    }
    for (const entry of MORE_SWITCHES) {
      expect(entry.label.trim().length).toBeGreaterThan(0);
      expect(entry.description.trim().length).toBeGreaterThan(0);
    }
  });

  it("defines unique, disjoint numeric option names with integer bounds", () => {
    expect(NUMBER_OPTIONS.length).toBe(2);
    const switchNames = new Set(
      [...DAILY_SWITCHES, ...MORE_SWITCHES].map((entry) => entry.name),
    );
    const numberNames = NUMBER_OPTIONS.map((option) => option.name);
    expect(new Set(numberNames).size).toBe(numberNames.length);
    for (const option of NUMBER_OPTIONS) {
      expect(switchNames.has(option.name)).toBe(false);
      expect(option.label.trim().length).toBeGreaterThan(0);
      expect(option.description.trim().length).toBeGreaterThan(0);
      expect(Number.isInteger(option.min)).toBe(true);
      expect(Number.isInteger(option.max)).toBe(true);
      expect(option.min).toBeLessThanOrEqual(option.max);
    }
  });

  it("keeps HUB_FEATURES in exact sync with contracts.json and featuresBefore unique", () => {
    expect(FEATURES).toEqual([...HUB_FEATURES]);
    expect(new Set(FEATURES).size).toBe(FEATURES.length);
    expect(FEATURES_BEFORE.length).toBeGreaterThan(0);
    expect(new Set(FEATURES_BEFORE).size).toBe(FEATURES_BEFORE.length);
    const all = new Set<string>(FEATURES);
    for (const feature of FEATURES_BEFORE) {
      expect(all.has(feature)).toBe(true);
    }
    expect(CONTRACTS.features).toEqual(FEATURES);

    // Compile-time guard: HubFeature must stay a literal union, not widen to `string`.
    const validFeature: HubFeature = "gameOptions";
    expect(all.has(validFeature)).toBe(true);
    // @ts-expect-error typo must be rejected at compile time
    const _invalidFeature: HubFeature = "gameOption";
    void _invalidFeature;
  });
});
