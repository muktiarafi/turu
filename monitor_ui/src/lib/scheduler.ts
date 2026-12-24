// Pure helpers for per-bot Scheduler playlist sanitization and status badge mapping.

import type { SchedulerEntry, SchedulerReply, StateTone } from "./types";

export const SCHEDULER_STATUS_KIND: ReadonlyMap<string, StateTone> = new Map([
  ["Queued", "off"],
  ["Running", "ok"],
  ["Completed", "ok"],
  ["Stopped", "warn"],
  ["Failed", "bad"],
  ["File Not Found", "bad"],
  ["Disconnected", "bad"],
]);

export function schedulerStatusTone(status: string): StateTone {
  return SCHEDULER_STATUS_KIND.get(status) ?? "off";
}

/** Sanitizes a `/scheduler` GET or POST response against malformed or duplicate remote entries. */
export function tidySchedulerReply(raw: unknown): SchedulerReply {
  const record =
    raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const rawEntries = Array.isArray(record.entries) ? record.entries : [];
  const seenIds = new Set<string>();
  const entries: SchedulerEntry[] = [];

  for (const item of rawEntries) {
    if (!item || typeof item !== "object") continue;
    const e = item as Record<string, unknown>;
    if (typeof e.id !== "string" || e.id.length === 0 || seenIds.has(e.id)) {
      continue;
    }
    seenIds.add(e.id);
    const path = typeof e.path === "string" ? e.path : "";
    const name =
      typeof e.name === "string" && e.name.length > 0
        ? e.name
        : (path.split(/[\\/]/).pop() || e.id);
    const status = typeof e.status === "string" ? e.status : "Queued";
    const seconds =
      typeof e.seconds === "number" && Number.isFinite(e.seconds)
        ? e.seconds
        : null;
    entries.push({ id: e.id, name, path, status, seconds });
  }

  return {
    running: record.running === true,
    summary: typeof record.summary === "string" ? record.summary : undefined,
    current:
      typeof record.current === "number" && Number.isInteger(record.current)
        ? record.current
        : null,
    entries,
  };
}
