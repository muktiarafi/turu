import { describe, expect, it } from "vitest";
import {
  computeGrowth,
  computeHourChart,
  computeMemoryChart,
  computeSixHourChart,
  computeTrace,
} from "../src/lib/charts";
import type { BotEntry, HistoryPoint } from "../src/lib/types";

const NOW = 1_700_000_400_000;

function makeBot(hour: (number | null)[]): BotEntry {
  return {
    id: "tab:0",
    label: "Tab 1",
    kind: "tab",
    online: true,
    hour,
    recent: [
      { seq: 1, at: NOW + 10_000, kind: "death", text: "Died" },
      { seq: 2, at: NOW - 180_000, kind: "drop", text: "Void Aura x1" },
    ],
  };
}

describe("chart geometry calculations", () => {
  it("computes compact sparklines with split runs across null gaps and trouble dots", () => {
    const hour: (number | null)[] = Array.from({ length: 30 }, () => null);
    hour[26] = 5;
    hour[27] = 10;
    hour[29] = 8;
    const trace = computeTrace(makeBot(hour), NOW);
    expect(trace.polylines.length).toBe(2);
    expect(trace.dots.some((d) => d.kind === "bad")).toBe(true);
    expect(trace.label).toContain("23 kills");
    expect(trace.label).toContain("1 death");
  });

  it("handles empty 1-hour and 6-hour datasets gracefully", () => {
    const emptyHour = computeHourChart(makeBot([]), NOW);
    expect(emptyHour.empty).toBe(true);

    const emptySix = computeSixHourChart([], "kills", NOW);
    expect(emptySix.empty).toBe(true);
  });

  it("accumulates 6-hour growth across run resets and ignores spent gold", () => {
    const base = Math.floor(NOW / 600_000) * 600_000 - 600_000;
    const points: HistoryPoint[] = [
      { at: base, kills: 10, gold: 1000, xp: 500, drops: 2 },
      { at: base + 120_000, kills: 20, gold: 1500, xp: 700, drops: 5 },
      // Script restarted (kills/drops reset to 4/1) and player spent gold (1500 -> 1000).
      { at: base + 240_000, kills: 4, gold: 1000, xp: 700, drops: 1 },
    ];
    const kills = computeGrowth(points, "kills", NOW);
    expect(Math.round(kills.total)).toBe(14);

    const gold = computeGrowth(points, "gold", NOW);
    expect(Math.round(gold.total)).toBe(500);

    // Points separated by more than GAP_MS (10 min) are ignored instead of stretched across the gap.
    const gapped: HistoryPoint[] = [
      { at: base - 1_200_000, kills: 0, gold: 0, xp: 0, drops: 0 },
      { at: base, kills: 999, gold: 999_999, xp: 999, drops: 99 },
    ];
    expect(computeGrowth(gapped, "kills", NOW).total).toBe(0);
  });

  it("renders non-empty 1-hour and 6-hour charts with marks, hits, and gold privacy caption", () => {
    const hour: (number | null)[] = Array.from({ length: 30 }, (_, i) =>
      i >= 25 ? i - 20 : null,
    );
    const hChart = computeHourChart(makeBot(hour), NOW);
    expect(hChart.empty).toBe(false);
    expect(hChart.polylines.length).toBe(1);
    expect(hChart.hits.length).toBe(30);
    expect(hChart.marks.length).toBeGreaterThan(0);
    expect(hChart.captionPrefix).toContain("9 at best");

    const base = Math.floor(NOW / 600_000) * 600_000 - 600_000;
    const points: HistoryPoint[] = [
      { at: base, kills: 0, gold: 10_000, xp: 0, drops: 0 },
      { at: base + 120_000, kills: 5, gold: 25_000, xp: 100, drops: 1 },
    ];
    const goldChart = computeSixHourChart(points, "gold", NOW);
    expect(goldChart.empty).toBe(false);
    expect(goldChart.captionPrefix).toBe("Gold in ten minutes. ");
    expect(goldChart.captionPriv).toContain("15,000 in all");
    expect(goldChart.captionSuffix).toBe(".");
  });

  it("computes memory charts only when at least two points exist", () => {
    expect(computeMemoryChart([[NOW, 100_000_000, 1_000_000_000]], "flat")).toBeNull();
    const chart = computeMemoryChart(
      [
        [NOW - 1_800_000, 200 * 1024 ** 2, 4 * 1024 ** 3],
        [NOW, 240 * 1024 ** 2, 3.9 * 1024 ** 3],
      ],
      "200 to 240 MB",
    );
    expect(chart).not.toBeNull();
    expect(chart?.pointsAttr.split(" ").length).toBe(2);
  });
});
