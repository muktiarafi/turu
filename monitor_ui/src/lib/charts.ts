// Pure chart geometry calculations for row sparklines, 1-hour / 6-hour bot charts,
// and 1-hour machine memory traces. Rendered declaratively by `Sparkline.svelte`.

import { fmt, plural, short } from "./format";
import { EVENT_KIND } from "./model";
import type { BotEntry, HistoryPoint, StateTone } from "./types";

const SLOT_MS = 120_000;
const SLOTS = 30;
/** Six hours in ten-minute steps. */
const STEP_MS = 600_000;
const STEPS = 36;
/** Gaps wider than this have unknown activity (`bot/src/monitor/hub.rs::GAP_MS`). */
const GAP_MS = 600_000;

export type MeasureField = "kills" | "gold" | "xp" | "drops";

export const MEASURES: readonly (readonly [MeasureField, string])[] = [
  ["kills", "Kills"],
  ["gold", "Gold"],
  ["xp", "XP"],
  ["drops", "Drops"],
];

export interface ChartMark {
  readonly slot: number;
  readonly kind: StateTone;
  readonly text: string;
}

export interface TraceData {
  readonly width: number;
  readonly height: number;
  readonly polylines: readonly string[];
  readonly dots: readonly {
    readonly cx: string;
    readonly cy: string;
    readonly kind: StateTone;
  }[];
  readonly label: string;
}

export interface LargeChartData {
  readonly empty: boolean;
  readonly width: number;
  readonly height: number;
  readonly gridY: readonly number[];
  readonly polylines: readonly string[];
  readonly marks: readonly {
    readonly xPct: string;
    readonly y: string;
    readonly kind: StateTone;
  }[];
  readonly hits: readonly {
    readonly x: string;
    readonly width: string;
    readonly title: string;
  }[];
  readonly fromLabel: string;
  readonly label: string;
  readonly captionPrefix: string;
  readonly captionPriv: string;
  readonly captionSuffix: string;
}

export interface MemoryChartData {
  readonly width: number;
  readonly height: number;
  readonly pointsAttr: string;
  readonly fromLabel: string;
  readonly words: string;
}

function makeScale(
  values: readonly (number | null)[],
  h: number,
  pad: number,
): (v: number) => string {
  const best = Math.max(
    1,
    ...values.filter((v): v is number => v != null),
  );
  return (v: number) => (h - pad - (v / best) * (h - 2 * pad)).toFixed(1);
}

function buildPolylines(
  values: readonly (number | null)[],
  x: (i: number) => string,
  y: (v: number) => string,
): string[] {
  const runs: string[][] = [[]];
  values.forEach((v, i) => {
    if (v == null) {
      if (runs[runs.length - 1].length > 0) runs.push([]);
    } else {
      runs[runs.length - 1].push(`${x(i)},${y(v)}`);
    }
  });
  return runs
    .filter((run) => run.length > 0)
    .map((run) => (run.length === 1 ? `${run[0]} ${run[0]}` : run.join(" ")));
}

function eventMarks(
  b: BotEntry,
  now: number,
): { readonly list: ChartMark[]; readonly counts: Record<string, number> } {
  const end = Math.floor(now / SLOT_MS);
  const counts: Record<string, number> = {};
  const list: ChartMark[] = [];
  for (const e of b.recent ?? []) {
    const slot = SLOTS - 1 - (end - Math.floor(e.at / SLOT_MS));
    const kind = EVENT_KIND[e.kind];
    if (slot < 0 || slot >= SLOTS || !kind) continue;
    counts[e.kind] = (counts[e.kind] ?? 0) + 1;
    list.push({ slot, kind, text: e.text ?? "" });
  }
  return { list, counts };
}

function hourInWords(b: BotEntry, now: number): string {
  const hour = b.hour ?? [];
  const known = hour.filter((v): v is number => v != null);
  if (known.length === 0) return "Last hour: nothing known yet";
  const { counts } = eventMarks(b, now);
  return (
    "Last hour: " +
    [
      plural(
        known.reduce((a, v) => a + v, 0),
        "kill",
      ),
      counts.drop ? plural(counts.drop, "drop") : "",
      counts.death ? plural(counts.death, "death") : "",
      counts.relogin ? plural(counts.relogin, "relogin") : "",
      counts.scriptError ? plural(counts.scriptError, "script error") : "",
    ]
      .filter(Boolean)
      .join(", ")
  );
}

/** Compact 96×26 sparkline shown in each roster row. */
export function computeTrace(b: BotEntry, now: number): TraceData {
  const width = 96;
  const height = 26;
  const hour = b.hour ?? [];
  const x = (i: number) => (1 + (i * (width - 2)) / (SLOTS - 1)).toFixed(1);
  const y = makeScale(hour, height, 3);
  const dots = eventMarks(b, now)
    .list.filter((m) => m.kind !== "ok" && hour[m.slot] != null)
    .map((m) => ({
      cx: x(m.slot),
      cy: y(hour[m.slot] as number),
      kind: m.kind,
    }));
  return {
    width,
    height,
    polylines: buildPolylines(hour, x, y),
    dots,
    label: hourInWords(b, now),
  };
}

function buildLargeChart(opts: {
  values: readonly (number | null)[];
  dots: readonly ChartMark[];
  from: number;
  step: number;
  unit: (v: number) => string;
  label: string;
  captionPrefix: string;
  captionPriv?: string;
  captionSuffix?: string;
}): LargeChartData {
  const width = 600;
  const height = 140;
  const pad = 8;
  const n = opts.values.length;
  if (n === 0 || opts.values.every((v) => v == null)) {
    return {
      empty: true,
      width,
      height,
      gridY: [],
      polylines: [],
      marks: [],
      hits: [],
      fromLabel: short(opts.from),
      label: opts.label,
      captionPrefix: opts.captionPrefix,
      captionPriv: opts.captionPriv ?? "",
      captionSuffix: opts.captionSuffix ?? "",
    };
  }
  const denom = Math.max(1, n - 1);
  const xNum = (i: number) => 4 + (i * (width - 8)) / denom;
  const x = (i: number) => xNum(i).toFixed(1);
  const y = makeScale(opts.values, height, pad);
  const wide = (width - 8) / denom;

  const hits = opts.values.map((v, i) => {
    const slotMarks = opts.dots
      .filter((d) => d.slot === i)
      .map((d) => `, ${d.text}`)
      .join("");
    return {
      x: (4 + (i - 0.5) * wide).toFixed(1),
      width: wide.toFixed(1),
      title: `${short(opts.from + i * opts.step)}: ${v == null ? "nothing known" : opts.unit(v)}${slotMarks}`,
    };
  });

  const marks = opts.dots
    .filter((d) => opts.values[d.slot] != null)
    .map((d) => ({
      xPct: `${((xNum(d.slot) / width) * 100).toFixed(2)}%`,
      y: y(opts.values[d.slot] as number),
      kind: d.kind,
    }));

  return {
    empty: false,
    width,
    height,
    gridY: [pad, height / 2, height - pad],
    polylines: buildPolylines(opts.values, x, y),
    marks,
    hits,
    fromLabel: short(opts.from),
    label: opts.label,
    captionPrefix: opts.captionPrefix,
    captionPriv: opts.captionPriv ?? "",
    captionSuffix: opts.captionSuffix ?? "",
  };
}

/** Detailed 1-hour chart for Overview. */
export function computeHourChart(b: BotEntry, now: number): LargeChartData {
  const values = b.hour ?? [];
  const from = (Math.floor(now / SLOT_MS) - SLOTS + 1) * SLOT_MS;
  const { list } = eventMarks(b, now);
  const best = Math.max(
    0,
    ...values.filter((v): v is number => v != null),
  );
  return buildLargeChart({
    values,
    dots: list,
    from,
    step: SLOT_MS,
    label: hourInWords(b, now),
    unit: (v) => plural(v, "kill"),
    captionPrefix: `Kills in two minutes, ${fmt(best)} at best.${list.length > 0 ? " Dots are drops and trouble." : ""}`,
  });
}

/** Computes ten-minute buckets over six hours from per-minute cumulative points. */
export function computeGrowth(
  points: readonly HistoryPoint[],
  field: MeasureField,
  now: number,
): {
  readonly first: number;
  readonly total: number;
  readonly values: (number | null)[];
  readonly seen: number;
} {
  const first = Math.floor(now / STEP_MS) - STEPS + 1;
  const steps: [number, number][] = Array.from({ length: STEPS }, () => [0, 0]);
  for (let i = 0; i < points.length - 1; i++) {
    const a = points[i];
    const b = points[i + 1];
    const took = b.at - a.at;
    if (took <= 0 || took > GAP_MS) continue;
    // Kills and drops restart at 0 per run; spent gold or XP reset on level-up are not gains.
    const restarts = field === "kills" || field === "drops";
    const grew = b[field] >= a[field] ? b[field] - a[field] : restarts ? b[field] : 0;
    const startSlot = Math.max(first, Math.floor(a.at / STEP_MS));
    const endSlot = Math.min(first + STEPS - 1, Math.floor(b.at / STEP_MS));
    for (let s = startSlot; s <= endSlot; s++) {
      const within =
        Math.min(b.at, (s + 1) * STEP_MS) - Math.max(a.at, s * STEP_MS);
      steps[s - first][0] += (grew * within) / took;
      steps[s - first][1] += within;
    }
  }
  return {
    first,
    total: steps.reduce((acc, [sum]) => acc + sum, 0),
    values: steps.map(([sum, seen]) =>
      seen >= 60_000 ? Math.round((sum * STEP_MS) / seen) : null,
    ),
    seen: steps.reduce((acc, [, seen]) => acc + seen, 0),
  };
}

/** Detailed 6-hour chart for Overview. */
export function computeSixHourChart(
  points: readonly HistoryPoint[],
  field: MeasureField,
  now: number,
): LargeChartData {
  const { first, values, total, seen } = computeGrowth(points, field, now);
  const label = MEASURES.find(([id]) => id === field)?.[1] ?? field;
  const hours = seen / 3_600_000;
  const sum = `${fmt(Math.round(total))} in all${hours >= 0.1 ? `, ${fmt(Math.round(total / hours))} an hour` : ""}`;
  return buildLargeChart({
    values,
    dots: [],
    from: first * STEP_MS,
    step: STEP_MS,
    unit: (v) => fmt(v),
    label: `${label} over six hours: ${sum}`,
    captionPrefix:
      field === "gold"
        ? "Gold in ten minutes. "
        : `${label} in ten minutes. ${sum}.`,
    captionPriv: field === "gold" ? sum : "",
    captionSuffix: field === "gold" ? "." : "",
  });
}

/** Machine memory chart over the last hour: `[[at, turuBytes, freeBytes], ...]`. */
export function computeMemoryChart(
  points: readonly (readonly [number, number, number])[],
  words: string,
): MemoryChartData | null {
  if (points.length < 2) return null;
  const width = 600;
  const height = 80;
  const t1 = points[points.length - 1][0];
  const t0 = t1 - 3_600_000;
  const vs = points.map((p) => p[1]);
  const low = Math.min(...vs);
  // Keep flat hours visually flat: changes under 64 MiB are not magnified.
  const range = Math.max(Math.max(...vs) - low, 64 * 1024 ** 2);
  const xy = points.map(
    (p) =>
      `${((Math.max(0, p[0] - t0) / 3_600_000) * width).toFixed(1)},${(height - 6 - ((p[1] - low) / range) * (height - 12)).toFixed(1)}`,
  );
  return {
    width,
    height,
    pointsAttr: xy.join(" "),
    fromLabel: short(t0),
    words,
  };
}
