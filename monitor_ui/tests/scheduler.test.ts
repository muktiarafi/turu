import { describe, expect, it } from "vitest";
import {
  schedulerStatusTone,
  tidySchedulerReply,
} from "../src/lib/scheduler";

describe("scheduler helpers", () => {
  it("maps known statuses and ignores Object.prototype keys", () => {
    expect(schedulerStatusTone("Running")).toBe("ok");
    expect(schedulerStatusTone("Completed")).toBe("ok");
    expect(schedulerStatusTone("Stopped")).toBe("warn");
    expect(schedulerStatusTone("Failed")).toBe("bad");
    expect(schedulerStatusTone("File Not Found")).toBe("bad");
    expect(schedulerStatusTone("Disconnected")).toBe("bad");
    expect(schedulerStatusTone("Queued")).toBe("off");
    expect(schedulerStatusTone("toString")).toBe("off");
    expect(schedulerStatusTone("constructor")).toBe("off");
    expect(schedulerStatusTone("__proto__")).toBe("off");
  });

  it("sanitizes malformed scheduler payloads and deduplicates entry IDs", () => {
    expect(tidySchedulerReply(null)).toEqual({
      running: false,
      summary: undefined,
      current: null,
      entries: [],
    });

    expect(
      tidySchedulerReply({
        running: true,
        summary: "Started at 14:20:00",
        current: 0,
        entries: "not-an-array",
      }),
    ).toEqual({
      running: true,
      summary: "Started at 14:20:00",
      current: 0,
      entries: [],
    });

    const cleaned = tidySchedulerReply({
      running: true,
      summary: "1 script",
      current: 0,
      entries: [
        null,
        { id: "", name: "empty id", path: "a.ts", status: "Queued" },
        { name: "missing id", path: "b.ts", status: "Queued" },
        {
          id: "e1",
          name: "GoldFarm.ts",
          path: "farm/GoldFarm.ts",
          status: "Running",
          seconds: 120,
        },
        {
          id: "e1",
          name: "Duplicate.ts",
          path: "farm/Duplicate.ts",
          status: "Queued",
          seconds: 5,
        },
        {
          id: "e2",
          name: "",
          path: "nation/Farm.ts",
          status: 42,
          seconds: Number.NaN,
        },
        {
          id: "e3",
          name: "",
          path: "",
          status: "Queued",
          seconds: null,
        },
      ],
    });

    expect(cleaned.entries).toEqual([
      {
        id: "e1",
        name: "GoldFarm.ts",
        path: "farm/GoldFarm.ts",
        status: "Running",
        seconds: 120,
      },
      {
        id: "e2",
        name: "Farm.ts",
        path: "nation/Farm.ts",
        status: "Queued",
        seconds: null,
      },
      {
        id: "e3",
        name: "e3",
        path: "",
        status: "Queued",
        seconds: null,
      },
    ]);
  });
});
