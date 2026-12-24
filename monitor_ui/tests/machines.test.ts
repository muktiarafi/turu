import { describe, expect, it } from "vitest";
import {
  computeMachineTrouble,
  formatBytes,
  formatRange,
  machineLine,
  processLine,
} from "../src/lib/machines";
import type { MachineHistory, MachineSnapshot } from "../src/lib/types";

const MB = 1024 ** 2;
const GB = 1024 ** 3;
const NOW = 1_700_000_000_000;

function makeMachine(overrides: Partial<MachineSnapshot> = {}): MachineSnapshot {
  return {
    host: "vps-1",
    os: "linux",
    cores: 4,
    cpuPercent: 42,
    memoryAvailable: 4 * GB,
    memoryTotal: 8 * GB,
    at: NOW,
    turu: [
      {
        id: "remote:vps-1:",
        machine: "vps-1",
        cpuPercent: 25,
        rss: 300 * MB,
        peakRss: 320 * MB,
      },
    ],
    ...overrides,
  };
}

describe("machine telemetry formatting and trouble detection", () => {
  it("formats bytes, ranges, machine lines, and process lines", () => {
    expect(formatBytes(512 * MB)).toBe("512 MB");
    expect(formatBytes(2.5 * GB)).toBe("2.5 GB");
    expect(formatRange(922 * MB, 976 * MB)).toBe("922 to 976 MB");
    expect(formatRange(980 * MB, 1.1 * GB)).toBe("980 MB to 1.1 GB");
    expect(machineLine(makeMachine())).toBe("CPU 42% · 4.0 GB free of 8.0 GB");
    expect(processLine(makeMachine().turu[0])).toBe("25% of a core, 300 MB");
  });

  it("detects sustained low memory, container pressure, high CPU, and memory growth", () => {
    const machine = makeMachine({
      memoryAvailable: 200 * MB,
      cpuBusySince: NOW - 6 * 60_000,
      turu: [
        {
          id: "remote:vps-1:",
          machine: "vps-1",
          cpuPercent: 80,
          rss: 950 * MB,
          peakRss: 960 * MB,
          container: { used: 0.95 * GB, limit: 1.0 * GB },
        },
      ],
    });

    const historyPoints: [number, number][] = Array.from({ length: 40 }, (_, i) => [
      NOW - (40 - i) * 60_000,
      (300 + i * 5) * MB,
    ]);
    const hours = new Map<string, MachineHistory>([
      [
        "vps-1",
        {
          points: [[NOW - 60_000, 900 * MB, 200 * MB]],
          turu: [{ id: "remote:vps-1:", points: historyPoints }],
        },
      ],
    ]);

    const troubles = computeMachineTrouble([machine], hours);
    const abouts = troubles.map((t) => t.about);
    expect(abouts).toEqual(["memory", "container", "cpu", "growth"]);
  });

  it("ignores low-memory alerts on Android", () => {
    const phone = makeMachine({
      host: "phone",
      os: "android",
      memoryAvailable: 100 * MB,
    });
    const hours = new Map<string, MachineHistory>([
      ["phone", { points: [[NOW - 60_000, 300 * MB, 100 * MB]], turu: [] }],
    ]);
    expect(computeMachineTrouble([phone], hours)).toEqual([]);
  });

  it("requires two consecutive low-memory readings and skips initial growth warmup", () => {
    // Only one low reading (prior minute still had plenty of free RAM) -> no memory alert.
    const singleDip = makeMachine({ memoryAvailable: 200 * MB });
    const dipHours = new Map<string, MachineHistory>([
      ["vps-1", { points: [[NOW - 60_000, 400 * MB, 3 * GB]], turu: [] }],
    ]);
    expect(computeMachineTrouble([singleDip], dipHours)).toEqual([]);

    // Short series (<60 points) whose growth happens solely inside the first 10 min warmup.
    const warmupSeries: [number, number][] = Array.from({ length: 35 }, (_, i) => [
      NOW - (35 - i) * 60_000,
      i < 10 ? (100 + i * 30) * MB : 400 * MB,
    ]);
    const warmupHours = new Map<string, MachineHistory>([
      [
        "vps-1",
        {
          points: [[NOW - 60_000, 400 * MB, 4 * GB]],
          turu: [{ id: "remote:vps-1:", points: warmupSeries }],
        },
      ],
    ]);
    expect(computeMachineTrouble([makeMachine()], warmupHours)).toEqual([]);
  });
});
