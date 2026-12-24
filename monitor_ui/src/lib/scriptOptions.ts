// Pure helpers for Script Options parsing, validation, payload serialization, and pre-start rules.

import type {
  BotEntry,
  ScriptOptionCategory,
  ScriptOptionDecl,
  ScriptOptionsReply,
} from "./types";

const UNSAFE_KEYS = new Set(["__proto__", "constructor", "prototype"]);

export const optionKey = (category: string, name: string): string =>
  JSON.stringify([category, name]);

export const parseOptionKey = (key: string): readonly [string, string] | null => {
  try {
    const parsed: unknown = JSON.parse(key);
    if (
      Array.isArray(parsed) &&
      parsed.length === 2 &&
      typeof parsed[0] === "string" &&
      typeof parsed[1] === "string"
    ) {
      return [parsed[0], parsed[1]];
    }
  } catch {
    // fall through
  }
  return null;
};

export const plainLabel = (text: unknown): string =>
  String(text ?? "").replaceAll("_", " ");

export const scriptFileName = (path: string | null | undefined): string =>
  String(path ?? "").split(/[\\/]/).pop() ?? "";

export const botScriptKey = (bot: BotEntry | null | undefined): string | null =>
  bot?.snapshot?.script.path ?? bot?.snapshot?.script.name ?? null;

export function parseWholeInt(value: unknown): number | null {
  const text = String(value ?? "").trim();
  if (!/^-?\d+$/.test(text)) return null;
  const parsed = Number(text);
  return Number.isSafeInteger(parsed) ? parsed : null;
}

function objectList(value: unknown): Record<string, unknown>[] {
  return Array.isArray(value)
    ? value.filter(
        (v): v is Record<string, unknown> => Boolean(v) && typeof v === "object",
      )
    : [];
}

/** Sanitizes a `/script/options` response so malformed or duplicate categories/options never crash rendering. */
export function tidyScriptOptions(raw: unknown): ScriptOptionsReply {
  const record =
    raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const seenCategories = new Set<string>();
  const categories: ScriptOptionCategory[] = [];

  for (const cat of objectList(record.categories)) {
    const catName =
      typeof cat.name === "string" && cat.name.length > 0
        ? cat.name
        : "Options";
    if (seenCategories.has(catName)) continue;
    seenCategories.add(catName);

    const seenOptions = new Set<string>();
    const options: ScriptOptionDecl[] = [];
    for (const o of objectList(cat.options)) {
      if (typeof o.name !== "string" || seenOptions.has(o.name)) continue;
      seenOptions.add(o.name);
      options.push({
        name: o.name,
        displayName:
          typeof o.displayName === "string" ? o.displayName : undefined,
        description:
          typeof o.description === "string" ? o.description : undefined,
        kind: typeof o.kind === "string" ? o.kind : "string",
        default: o.default,
        choices: Array.isArray(o.choices)
          ? [
              ...new Set(
                o.choices.filter((c): c is string => typeof c === "string"),
              ),
            ]
          : undefined,
        item: typeof o.item === "string" ? o.item : null,
        value: o.value,
      });
    }
    categories.push({ name: catName, options });
  }

  return {
    script: typeof record.script === "string" ? record.script : null,
    options: typeof record.options === "string" ? record.options : "none",
    file: typeof record.file === "string" ? record.file : null,
    storage: typeof record.storage === "string" ? record.storage : null,
    saved: typeof record.saved === "boolean" ? record.saved : undefined,
    dontPreconfigure: record.dontPreconfigure === true,
    categories,
  };
}

export function findOptionDecl(
  opts: ScriptOptionsReply | null | undefined,
  key: string,
): ScriptOptionDecl | null {
  if (!opts) return null;
  const parsed = parseOptionKey(key);
  if (!parsed) return null;
  const [category, name] = parsed;
  return (
    opts.categories
      .find((c) => c.name === category)
      ?.options.find((o) => o.name === name) ?? null
  );
}

/**
 * Matches desktop & Android pre-start behavior: prompt before starting when the script declares
 * options and either doesn't set `dontPreconfigure`, or declares CoreBots' `SkipOption` and it
 * isn't checked.
 */
export function shouldConfigureOptions(
  opts: ScriptOptionsReply | null | undefined,
): boolean {
  if (!opts || opts.options === "none") return false;
  const cats = Array.isArray(opts.categories)
    ? opts.categories.filter(
        (c): c is ScriptOptionCategory =>
          Boolean(c) &&
          typeof c === "object" &&
          Array.isArray(c.options) &&
          c.options.length > 0,
      )
    : [];
  if (cats.length === 0) return false;
  if (opts.dontPreconfigure !== true) return true;
  for (const cat of cats) {
    const skip = cat.options.find((o) => o && o.name === "SkipOption");
    if (skip) return skip.value !== true;
  }
  return false;
}

/**
 * Builds the JSON body expected by `POST /script/options` and `POST /script/start`:
 * plain `"Options"` fields sit at the top level and grouped categories sit under their group name.
 */
export function buildOptionsPayload(
  edits: Iterable<readonly [string, unknown]>,
): Record<string, unknown> {
  const payload = Object.create(null) as Record<string, unknown>;
  for (const [key, value] of edits) {
    const parsed = parseOptionKey(key);
    if (!parsed) continue;
    const [category, name] = parsed;
    if (UNSAFE_KEYS.has(category) || UNSAFE_KEYS.has(name)) continue;
    if (category === "Options") {
      payload[name] = value;
    } else {
      const existing = payload[category];
      let group: Record<string, unknown>;
      if (existing && typeof existing === "object") {
        group = existing as Record<string, unknown>;
      } else {
        group = Object.create(null) as Record<string, unknown>;
        payload[category] = group;
      }
      group[name] = value;
    }
  }
  return payload;
}
