// Pure data normalizers and view helpers for Launch, Army Queue, Butler, Machines,
// and Quick Select saved groups. Zero DOM globals so Vitest runs directly in Node.

import { can, inGame, nameOf } from "./model";
import type {
  ArmyQueueReply,
  BotEntry,
  ButlerAccount,
  ButlerFollowing,
  ButlerReply,
  Capabilities,
  HostAccountsReply,
  LaunchAccountsReply,
  LaunchFailure,
  ProcessUsage,
  QueueMember,
  QueueStep,
  SavedAccount,
  SavedGroup,
  StateTone,
} from "./types";

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function stringList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string");
}

function uniqueNames(value: unknown): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of stringList(value)) {
    const trimmed = item.trim();
    if (!trimmed) continue;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(trimmed);
  }
  return out;
}

function strictFiniteNumber(value: unknown): number | null {
  if (value == null || value === "" || typeof value === "boolean") return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

function nonNegativeInt(value: unknown, fallback = 0): number {
  const n = strictFiniteNumber(value);
  return n != null && n >= 0 ? Math.trunc(n) : fallback;
}

// Launch ---------------------------------------------------------------------------------------

export const LAUNCH_MODE_LABELS: Readonly<Record<string, string>> = {
  tab: "In a tab",
  window: "In its own window",
  headless: "In a tab (hidden / No Flash)",
};

export function launchModeLabel(mode: string): string {
  return Object.hasOwn(LAUNCH_MODE_LABELS, mode)
    ? LAUNCH_MODE_LABELS[mode]
    : mode;
}

export function tidyHostAccounts(raw: unknown): HostAccountsReply {
  const rec = asRecord(raw);
  const seenUsers = new Set<string>();
  const accounts: SavedAccount[] = [];
  if (Array.isArray(rec.accounts)) {
    for (const item of rec.accounts) {
      const a = asRecord(item);
      const username = typeof a.username === "string" ? a.username : "";
      if (!username) continue;
      const key = username.toLowerCase();
      if (seenUsers.has(key)) continue;
      seenUsers.add(key);
      const displayName =
        typeof a.displayName === "string" ? a.displayName : "";
      const label =
        typeof a.label === "string" && a.label
          ? a.label
          : displayName || username;
      accounts.push({
        username,
        displayName,
        label,
        tags: stringList(a.tags),
        groups: stringList(a.groups),
        online: a.online === true,
      });
    }
  }

  const seenGroups = new Set<string>();
  const groups: SavedGroup[] = [];
  if (Array.isArray(rec.groups)) {
    for (const item of rec.groups) {
      const g = asRecord(item);
      const name = typeof g.name === "string" ? g.name : "";
      if (!name) continue;
      const key = name.toLowerCase();
      if (seenGroups.has(key)) continue;
      seenGroups.add(key);
      const members = uniqueNames(g.accounts);
      groups.push({
        name,
        accounts: members,
        onlineCount: nonNegativeInt(g.onlineCount, 0),
        totalCount: nonNegativeInt(g.totalCount, members.length),
      });
    }
  }

  return {
    available: rec.available !== false,
    accounts,
    groups,
    server: typeof rec.server === "string" ? rec.server : "",
    mode: typeof rec.mode === "string" ? rec.mode : "",
    autoStart: rec.autoStart === true,
    script: typeof rec.script === "string" ? rec.script : "",
  };
}

export function tidyLaunchReply(raw: unknown): {
  readonly launched: readonly string[];
  readonly skipped: readonly string[];
  readonly failed: readonly LaunchFailure[];
} {
  const rec = asRecord(raw) as LaunchAccountsReply & Record<string, unknown>;
  const failed: LaunchFailure[] = [];
  if (Array.isArray(rec.failed)) {
    for (const item of rec.failed) {
      if (!item || typeof item !== "object" || Array.isArray(item)) continue;
      const entry = item as Record<string, unknown>;
      const username = typeof entry.username === "string" ? entry.username : "";
      const error =
        typeof entry.error === "string" && entry.error
          ? entry.error
          : "Launch failed.";
      failed.push({ username, error });
    }
  }
  return {
    launched: stringList(rec.launched),
    skipped: stringList(rec.skipped),
    failed,
  };
}

export function filterSavedAccounts(
  accounts: readonly SavedAccount[],
  filter: string,
): SavedAccount[] {
  const q = filter.trim().toLowerCase();
  if (!q) return [...accounts];
  return accounts.filter((a) =>
    `${a.label} ${a.username} ${a.tags.join(" ")} ${a.groups.join(" ")}`
      .toLowerCase()
      .includes(q),
  );
}

/** Matches a saved account group's members (username or display label) against shown bots. */
export function botsInSavedGroup(
  group: SavedGroup,
  accounts: readonly SavedAccount[],
  shownBots: readonly BotEntry[],
): BotEntry[] {
  const byUser = new Map<string, string>();
  for (const a of accounts) {
    if (a.label) byUser.set(a.username.toLowerCase(), a.label.toLowerCase());
  }
  const members = new Set<string>();
  for (const u of group.accounts) {
    const low = u.toLowerCase();
    members.add(low);
    const label = byUser.get(low);
    if (label) members.add(label);
  }
  return shownBots.filter(
    (b) =>
      members.has(nameOf(b).toLowerCase()) ||
      members.has((b.label ?? "").toLowerCase()),
  );
}

// Army Queue -----------------------------------------------------------------------------------

export const QUEUE_STEP_KIND: Readonly<Record<string, StateTone>> = {
  Pending: "off",
  Running: "ok",
  Completed: "ok",
};

export const QUEUE_MEMBER_KIND: Readonly<Record<string, StateTone>> = {
  Idle: "off",
  Waiting: "off",
  "Launching...": "warn",
  Running: "ok",
  Finished: "ok",
  "Account Missing": "bad",
  "Launch Failed": "bad",
  "Already Open": "warn",
  "Didn't Start": "bad",
};

export function queueStepTone(status: string): StateTone {
  return Object.hasOwn(QUEUE_STEP_KIND, status)
    ? QUEUE_STEP_KIND[status]
    : "off";
}

export function queueMemberTone(status: string): StateTone {
  return Object.hasOwn(QUEUE_MEMBER_KIND, status)
    ? QUEUE_MEMBER_KIND[status]
    : "off";
}

export function fileNameOf(path: string | null | undefined): string {
  return String(path ?? "")
    .split(/[\\/]/)
    .pop() ?? "";
}

export function tidyArmyQueue(raw: unknown): ArmyQueueReply {
  const rec = asRecord(raw);
  const cfg = asRecord(rec.config);
  const st = asRecord(rec.status);

  const steps: QueueStep[] = [];
  if (Array.isArray(cfg.steps)) {
    for (const stepItem of cfg.steps) {
      const s = asRecord(stepItem);
      const members: QueueMember[] = [];
      if (Array.isArray(s.accounts)) {
        for (const memItem of s.accounts) {
          const m = asRecord(memItem);
          const username = typeof m.username === "string" ? m.username : "";
          const displayName =
            typeof m.displayName === "string" ? m.displayName : "";
          const label =
            typeof m.label === "string" && m.label
              ? m.label
              : displayName || username;
          const scriptPath =
            typeof m.scriptPath === "string" && m.scriptPath
              ? m.scriptPath
              : null;
          const scriptLabel =
            typeof m.scriptLabel === "string" && m.scriptLabel
              ? m.scriptLabel
              : scriptPath
                ? fileNameOf(scriptPath)
                : "(Uses Squad Script)";
          members.push({
            username,
            displayName,
            label,
            scriptPath,
            scriptLabel,
            status: typeof m.status === "string" ? m.status : "Idle",
          });
        }
      }
      steps.push({
        name: typeof s.name === "string" ? s.name : "",
        scriptPath:
          typeof s.scriptPath === "string" && s.scriptPath
            ? s.scriptPath
            : null,
        status: typeof s.status === "string" ? s.status : "Pending",
        accounts: members,
      });
    }
  }

  const seenPresets = new Set<string>();
  const presets: string[] = [];
  for (const name of stringList(rec.presets)) {
    if (!name || seenPresets.has(name)) continue;
    seenPresets.add(name);
    presets.push(name);
  }

  const progressNum = strictFiniteNumber(st.progress);
  return {
    available: rec.available !== false,
    config: {
      name: typeof cfg.name === "string" ? cfg.name : "",
      delayBetweenStepsSeconds: nonNegativeInt(cfg.delayBetweenStepsSeconds, 0),
      delayBetweenLaunchesSeconds: nonNegativeInt(
        cfg.delayBetweenLaunchesSeconds,
        0,
      ),
      timeoutMinutes: nonNegativeInt(cfg.timeoutMinutes, 0),
      steps,
    },
    presets,
    status: {
      running: st.running === true,
      paused: st.paused === true,
      canPause: st.canPause === true,
      canResume: st.canResume === true,
      text: typeof st.text === "string" ? st.text : "",
      activeStep: nonNegativeInt(st.activeStep, 0),
      progress:
        progressNum != null ? Math.max(0, Math.min(100, progressNum)) : 0,
    },
  };
}

// Butler ---------------------------------------------------------------------------------------

/** Online bots whose Turu supports Butler, preferring logged-in tabs first. */
export function butlerCandidates(
  bots: readonly BotEntry[],
  hostCaps: Capabilities | null | undefined,
): BotEntry[] {
  return bots
    .filter((b) => b.online && can(b, "butler", hostCaps))
    .sort(
      (a, b) =>
        Number(inGame(b)) - Number(inGame(a)) ||
        Number(b.id.includes("tab:")) - Number(a.id.includes("tab:")),
    );
}

export function tidyButlerReply(raw: unknown): ButlerReply {
  const rec = asRecord(raw);
  const rawFollowing =
    rec.following && typeof rec.following === "object" && !Array.isArray(rec.following)
      ? (rec.following as Record<string, unknown>)
      : null;
  const following: ButlerFollowing | null =
    rawFollowing && typeof rawFollowing.master === "string" && rawFollowing.master
      ? {
          master: rawFollowing.master,
          summoned: rawFollowing.summoned === true,
          parked: rawFollowing.parked === true,
        }
      : null;

  const seenAccounts = new Set<string>();
  const accounts: ButlerAccount[] = [];
  if (Array.isArray(rec.accounts)) {
    for (const item of rec.accounts) {
      const a = asRecord(item);
      const username = typeof a.username === "string" ? a.username : "";
      if (!username) continue;
      const key = username.toLowerCase();
      if (seenAccounts.has(key)) continue;
      seenAccounts.add(key);
      accounts.push({
        username,
        server: typeof a.server === "string" ? a.server : "",
        map: typeof a.map === "string" ? a.map : "",
        cell: typeof a.cell === "string" ? a.cell : "",
        class: typeof a.class === "string" ? a.class : "",
        attacking: a.attacking === true,
        following: typeof a.following === "string" ? a.following : "",
        script: typeof a.script === "string" ? a.script : "",
        parking: a.parking === true,
        summoned: a.summoned === true,
        unavailable: typeof a.unavailable === "string" ? a.unavailable : "",
      });
    }
  }

  return {
    enabled: rec.enabled === true,
    username: typeof rec.username === "string" ? rec.username : "",
    server: typeof rec.server === "string" ? rec.server : "",
    following,
    followers: uniqueNames(rec.followers),
    accounts,
    message: typeof rec.message === "string" ? rec.message : undefined,
  };
}

// Machines -------------------------------------------------------------------------------------

export interface ProcessLabelInfo {
  readonly title: string;
  readonly privTitle: boolean;
  readonly runners: readonly string[];
}

/** Formats a Turu process row label without raw HTML so character names blur in Streamer Mode. */
export function processLabelInfo(
  proc: ProcessUsage,
  bots: readonly BotEntry[],
): ProcessLabelInfo {
  if (proc.id != null && !proc.id.endsWith(":")) {
    return {
      title: proc.label || proc.id,
      privTitle: true,
      runners: [],
    };
  }
  const procId = proc.id ?? null;
  const runs = bots.filter(
    (b) =>
      b.online &&
      (procId == null
        ? b.kind === "tab"
        : b.id.startsWith(procId) &&
          !b.id.slice(procId.length).startsWith("army:")),
  );
  return {
    title:
      procId == null
        ? "Turu (this monitor)"
        : `Turu on ${proc.machine ?? "remote"}`,
    privTitle: false,
    runners: runs.map(nameOf),
  };
}
