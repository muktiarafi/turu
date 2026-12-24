// Pure helpers for Search Scripts picker normalization, formatting, status copy, and routes.

import { plural } from "./format";
import { LOAD, START } from "./model";
import type { BotEntry, PickerStatusFilter, ScriptListItem } from "./types";

export const PICKER_PAGE = 50;
export const PICKER_TYPING_MS = 200;

export const PICKER_SHOW: readonly (readonly [PickerStatusFilter, string])[] = [
  ["", "All"],
  ["downloaded", "Downloaded"],
  ["outdated", "Outdated"],
  ["local", "Local"],
];

/** Status badge labels; `not_downloaded` renders nothing in the list row. */
export const SCRIPT_STATUS_LABELS: ReadonlyMap<string, string> = new Map([
  ["up_to_date", "Downloaded"],
  ["outdated", "Outdated"],
  ["modified", "Edited locally"],
  ["local", "Local"],
  ["removed", "Removed from repo"],
]);

/** Some script headers literally contain `"null"`. */
export function cleanScriptText(value: unknown): string {
  return typeof value !== "string" || /^\s*(null)?\s*$/i.test(value)
    ? ""
    : value.trim();
}

export function cleanStringList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((v): v is string => typeof v === "string")
    : [];
}

export function parseScriptTime(value: unknown): number {
  return Date.parse(cleanScriptText(value)) || 0;
}

export function normalizeScriptRow(raw: unknown): ScriptListItem | null {
  if (!raw || typeof raw !== "object") return null;
  const s = raw as Record<string, unknown>;
  if (typeof s.path !== "string") return null;
  return {
    path: s.path,
    name: cleanScriptText(s.name),
    description: cleanScriptText(s.description),
    status: cleanScriptText(s.status),
    size: typeof s.size === "number" && Number.isFinite(s.size) ? s.size : 0,
    updated: parseScriptTime(s.updated),
  };
}

export function scriptBaseName(path: string): string {
  return (path.split("/").pop() ?? path).replace(/\.[tj]s$/, "");
}

export function scriptTitle(s: Pick<ScriptListItem, "name" | "path">): string {
  return s.name || scriptBaseName(s.path);
}

export function folderLabel(name: string): string {
  return name ? name.charAt(0).toUpperCase() + name.slice(1) : "";
}

export function formatBytes(n: number): string {
  return n < 1024 ? `${n} B` : `${Math.round(n / 1024)} KB`;
}

export function formatScriptDay(at: number): string {
  return new Date(at).toLocaleDateString([], {
    day: "numeric",
    month: "short",
    year: "numeric",
  });
}

export function isScriptLoadedOnBot(
  path: string,
  bot: BotEntry | undefined,
): boolean {
  const loaded = bot?.snapshot?.script.path ?? "";
  if (!loaded) return false;
  return `/${loaded.replaceAll("\\", "/")}`.endsWith(`/scripts/${path}`);
}

export function scriptStatusNote(
  status: string,
  depsCount: number,
  multiMachine: boolean,
  machineName: string,
): string {
  const here = multiMachine ? "each machine" : machineName;
  switch (status) {
    case "not_downloaded":
      return `Will download this script${depsCount ? ` and ${plural(depsCount, "required file")}` : ""} to ${here}.`;
    case "outdated":
      return "Will download the latest version before loading.";
    case "modified":
      return "Edited locally — loading will keep your local changes.";
    case "local":
      return multiMachine
        ? `Only exists on ${machineName} — bots on other machines can't load it.`
        : "Local script (not from the repository).";
    case "removed":
      return "No longer in the repository, but your downloaded copy can still be loaded.";
    default:
      return "";
  }
}

export function scriptLoadRoute(
  what: "load" | "start",
  path: string,
  stop: boolean,
): string {
  if (what === "start") {
    return `${START.route}${stop ? "?stop=1" : ""}`;
  }
  return `${LOAD.route}?path=${encodeURIComponent(path)}&download=1${stop ? "&stop=1" : ""}`;
}
