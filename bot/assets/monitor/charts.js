// The lines: a bot's last hour in its row and large, its six hours, and a machine's memory.

import { app } from "./api.js";
import { EVENT_KIND } from "./model.js";
import { esc, fmt, plural, short } from "./ui.js";

const SLOT_MS = 120000, SLOTS = 30;
/** Six hours in ten-minute steps. */
const STEP_MS = 600000, STEPS = 36;
/** Nothing is known of the time between two points further apart (bot/src/monitor/hub.rs, `GAP_MS`). */
const GAP_MS = 600000;

/** Where a point is drawn: the values' own best is the top, and 0 the bottom. */
const scale = (values, h, pad) => {
  const best = Math.max(1, ...values.filter(v => v != null));
  return v => (h - pad - v / best * (h - 2 * pad)).toFixed(1);
};
/** One line for each stretch that's known. */
function lines(values, x, y) {
  const runs = [[]];
  values.forEach((v, i) => v == null ? runs.at(-1).length && runs.push([]) : runs.at(-1).push(`${x(i)},${y(v)}`));
  return runs.filter(r => r.length).map(r => `<polyline points="${r.join(" ")}${r.length === 1 ? ` ${r[0]}` : ""}"/>`).join("");
}

/** The last hour's events, by their place in the hour. */
function marks(b) {
  const end = Math.floor(app.state.now / SLOT_MS), counts = {};
  const list = [];
  for (const e of b.recent ?? []) {
    const slot = SLOTS - 1 - (end - Math.floor(e.at / SLOT_MS));
    const kind = EVENT_KIND[e.kind];
    if (slot < 0 || slot >= SLOTS || !kind) continue;
    counts[e.kind] = (counts[e.kind] ?? 0) + 1;
    list.push({ slot, kind, text: e.text });
  }
  return { list, counts };
}
/** The hour in words, for those who can't see the line. */
function inWords(b) {
  const hour = b.hour ?? [], known = hour.filter(v => v != null);
  if (!known.length) return "Last hour: nothing known yet";
  const { counts } = marks(b);
  return "Last hour: " + [
    plural(known.reduce((a, v) => a + v, 0), "kill"),
    counts.drop && plural(counts.drop, "drop"),
    counts.death && plural(counts.death, "death"),
    counts.relogin && plural(counts.relogin, "relogin"),
    counts.scriptError && plural(counts.scriptError, "script error"),
  ].filter(Boolean).join(", ");
}

/** A row's last hour. */
export function trace(b) {
  const w = 96, h = 26, hour = b.hour ?? [];
  const x = i => (1 + i * (w - 2) / (SLOTS - 1)).toFixed(1), y = scale(hour, h, 3);
  const dots = marks(b).list.filter(m => m.kind !== "ok" && hour[m.slot] != null)
    .map(m => `<circle class="${m.kind}" r="2.5" cx="${x(m.slot)}" cy="${y(hour[m.slot])}"/>`).join("");
  const said = esc(inWords(b));
  return `<svg class="trace" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="${said}"><title>${said}</title><line x1="1" x2="${w - 1}" y1="${h - 3}" y2="${h - 3}"/>${lines(hour, x, y)}${dots}</svg>`;
}

/** A large chart: the line, its best, marks, what each stretch held when pointed at, and its caption (markup). */
function chart({ values, dots, from, step, unit, caption, label }) {
  const w = 600, h = 140, pad = 8, n = values.length;
  const x = i => (4 + i * (w - 8) / (n - 1)).toFixed(1), y = scale(values, h, pad);
  if (values.every(v => v == null)) return `<p class="quiet">Nothing known yet. A point is added every minute while the bot plays.</p>`;
  const grid = [pad, h / 2, h - pad].map(at => `<line x1="0" x2="${w}" y1="${at}" y2="${at}"/>`).join("");
  const wide = (w - 8) / (n - 1);
  const hits = values.map((v, i) => `<rect x="${(4 + (i - 0.5) * wide).toFixed(1)}" y="0" width="${wide.toFixed(1)}" height="${h}"><title>${esc(`${short(from + i * step)}: ${v == null ? "nothing known" : unit(v)}${dots.filter(d => d.slot === i).map(d => `, ${d.text}`).join("")}`)}</title></rect>`).join("");
  // The marks are drawn over the stretched line, so they stay round.
  const marks = dots.filter(d => values[d.slot] != null)
    .map(d => `<svg x="${(x(d.slot) / w * 100).toFixed(2)}%" y="${y(values[d.slot])}" overflow="visible"><circle class="${d.kind}" r="4"/></svg>`).join("");
  return `<div class="chart" role="img" aria-label="${esc(label)}"><svg class="plot" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">${grid}${lines(values, x, y)}</svg><svg class="marks" height="${h}" width="100%">${marks}</svg><svg class="hits" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">${hits}</svg></div><div class="axis"><span>${short(from)}</span><span>${caption}</span><span>now</span></div>`;
}

export function hourChart(b) {
  const values = b.hour ?? [], from = (Math.floor(app.state.now / SLOT_MS) - SLOTS + 1) * SLOT_MS;
  const { list } = marks(b), best = Math.max(0, ...values.filter(v => v != null));
  return chart({
    values, dots: list, from, step: SLOT_MS, label: inWords(b), unit: v => plural(v, "kill"),
    caption: `Kills in two minutes, ${fmt(best)} at best.${list.length ? " Dots are drops and trouble." : ""}`,
  });
}

/** How much `field` grew in each ten minutes, from the bot's points a minute apart. */
function growth(points, field, now) {
  const first = Math.floor(now / STEP_MS) - STEPS + 1;
  const steps = Array.from({ length: STEPS }, () => [0, 0]);
  points.slice(1).forEach((b, i) => {
    const a = points[i], took = b.at - a.at;
    if (took <= 0 || took > GAP_MS) return;
    // Kills and drops start at 0 with every run; gold spent and a level's XP are no gain.
    const restarts = field === "kills" || field === "drops";
    const grew = b[field] >= a[field] ? b[field] - a[field] : restarts ? b[field] : 0;
    for (let s = Math.max(first, Math.floor(a.at / STEP_MS)); s <= Math.floor(b.at / STEP_MS) && s < first + STEPS; s++) {
      const within = Math.min(b.at, (s + 1) * STEP_MS) - Math.max(a.at, s * STEP_MS);
      steps[s - first][0] += grew * within / took;
      steps[s - first][1] += within;
    }
  });
  return { first, total: steps.reduce((a, s) => a + s[0], 0), values: steps.map(([sum, seen]) => seen >= 60000 ? Math.round(sum * STEP_MS / seen) : null), seen: steps.reduce((a, s) => a + s[1], 0) };
}
export const MEASURES = [["kills", "Kills"], ["gold", "Gold"], ["xp", "XP"], ["drops", "Drops"]];
export function sixHourChart(points, field) {
  const { first, values, total, seen } = growth(points, field, app.state.now);
  const label = MEASURES.find(m => m[0] === field)[1], hours = seen / 3600000;
  const sum = `${fmt(Math.round(total))} in all${hours >= 0.1 ? `, ${fmt(Math.round(total / hours))} an hour` : ""}`;
  return chart({
    values, dots: [], from: first * STEP_MS, step: STEP_MS, unit: v => fmt(v),
    caption: field === "gold" ? `Gold in ten minutes. <span class="priv">${sum}</span>.` : `${label} in ten minutes. ${sum}.`, label: `${label} over six hours: ${sum}`,
  });
}

/** Turu's memory over a machine's last hour: [[at, Turu's, free], ...]. */
export function memoryChart(points, words) {
  const w = 600, h = 80, t1 = points.at(-1)[0], t0 = t1 - 3600000;
  const vs = points.map(p => p[1]), low = Math.min(...vs);
  // A flat hour stays flat: less than 64 MB of change isn't magnified.
  const range = Math.max(Math.max(...vs) - low, 64 * 1024 ** 2);
  const xy = points.map(p => `${(Math.max(0, p[0] - t0) / 3600000 * w).toFixed(1)},${(h - 6 - (p[1] - low) / range * (h - 12)).toFixed(1)}`);
  return `<div class="chart low" role="img" aria-label="${esc(words)}"><svg class="plot" viewBox="0 0 ${w} ${h}" preserveAspectRatio="none"><line x1="0" x2="${w}" y1="${h - 2}" y2="${h - 2}"/><polyline points="${xy.join(" ")}"/></svg></div><div class="axis"><span>${short(t0)}</span><span>${esc(words)}</span><span>now</span></div>`;
}
