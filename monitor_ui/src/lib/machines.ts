// Pure machine telemetry formatting and trouble detection (docs/MONITOR_RESOURCES_PROPOSAL.md).

import type {
  MachineHistory,
  MachineSnapshot,
  MachineTrouble,
  ProcessUsage,
} from "./types";

const GB = 1024 ** 3;
const MB = 1024 ** 2;
const LOW_FREE_SHARE = 0.1;
const LOW_FREE_BYTES = 300 * MB;
const CONTAINER_SHARE = 0.9;
const GROWTH_PER_HOUR = 100 * MB;
const GROWTH_WARMUP_MS = 10 * 60_000;
const GROWTH_SPAN_MS = 20 * 60_000;
const BUSY_FOR_MS = 5 * 60_000;

export const SYSTEMS = new Map<string, string>([
  ["macos", "macOS"],
  ["linux", "Linux"],
  ["windows", "Windows"],
  ["android", "Android"],
]);

export const formatBytes = (n: number | null | undefined): string =>
  n == null
    ? "–"
    : n >= GB
      ? `${(n / GB).toFixed(1)} GB`
      : `${Math.round(n / MB)} MB`;

export const formatGb = (n: number): string => (n / GB).toFixed(1);

export const formatCpu = (p: number | null | undefined): string =>
  p == null ? "–" : `${Math.round(p)}%`;

export const memoryOf = (t: ProcessUsage): number => t.footprint ?? t.rss;

/** "922 to 976 MB"; "980 MB to 1.1 GB" when the units differ. */
export function formatRange(a: number, b: number): string {
  const x = formatBytes(a);
  const y = formatBytes(b);
  return x.slice(-2) === y.slice(-2)
    ? `${x.slice(0, -3)} to ${y}`
    : `${x} to ${y}`;
}

export const machineName = (m: MachineSnapshot): string =>
  m.turu[0]?.machine ?? "This PC";

/** Finds the machine carrying a roster group name. */
export function machineNamed(
  machines: readonly MachineSnapshot[],
  name: string,
): MachineSnapshot | undefined {
  return machines.find((m) =>
    m.turu.some((t) => (t.machine ?? "This PC") === name),
  );
}

export function processLine(t: ProcessUsage): string {
  const base = `${formatCpu(t.cpuPercent)} of a core, ${formatBytes(memoryOf(t))}`;
  return t.container
    ? `${base}, container ${formatGb(t.container.used)} of ${formatGb(t.container.limit)} GB`
    : base;
}

/** "CPU 38% · 9.2 GB free of 24.0 GB". */
export function machineLine(m: MachineSnapshot): string {
  return [
    m.cpuPercent != null ? `CPU ${formatCpu(m.cpuPercent)}` : "",
    `${formatBytes(m.memoryAvailable)} free of ${formatBytes(m.memoryTotal)}`,
  ]
    .filter(Boolean)
    .join(" · ");
}

function processName(t: ProcessUsage): string {
  if (t.id == null) return "Turu on this PC";
  if (t.id.endsWith(":")) return `Turu on ${t.machine ?? "remote"}`;
  return t.label ?? t.id;
}

/** Detects low memory, container pressure, sustained high CPU, and sustained memory growth. */
export function computeMachineTrouble(
  machines: readonly MachineSnapshot[],
  hoursByHost: ReadonlyMap<string, MachineHistory>,
): MachineTrouble[] {
  const out: MachineTrouble[] = [];
  for (const m of machines) {
    const who = machineName(m);
    const history = hoursByHost.get(m.host);
    const isLow = (free: number) =>
      free < m.memoryTotal * LOW_FREE_SHARE || free < LOW_FREE_BYTES;

    // Require two readings in a row (~30 s apart). Android intentionally keeps RAM full.
    const before = history?.points
      .filter((p) => p[0] <= m.at - 30_000)
      .at(-1);
    if (
      m.os !== "android" &&
      isLow(m.memoryAvailable) &&
      before &&
      isLow(before[2])
    ) {
      out.push({
        host: m.host,
        who,
        kind: "bad",
        about: "memory",
        why: `Almost out of memory: ${formatBytes(m.memoryAvailable)} free of ${formatGb(m.memoryTotal)} GB. Stop a bot or add memory.`,
      });
    }

    for (const t of m.turu) {
      if (t.container && t.container.used > t.container.limit * CONTAINER_SHARE) {
        out.push({
          host: m.host,
          who: processName(t),
          secret: true,
          kind: "bad",
          about: "container",
          id: t.id,
          why: `At ${formatGb(t.container.used)} of its container's ${formatGb(t.container.limit)} GB limit.`,
        });
      }
    }

    if (m.cpuBusySince && m.at - m.cpuBusySince >= BUSY_FOR_MS) {
      out.push({
        host: m.host,
        who,
        kind: "warn",
        about: "cpu",
        why: `CPU over 90% for ${Math.round((m.at - m.cpuBusySince) / 60_000)} minutes.`,
      });
    }

    for (const series of history?.turu ?? []) {
      const proc = m.turu.find((t) => t.id === series.id);
      const pts =
        series.points.length >= 60
          ? series.points
          : series.points.filter(
              (p) => p[0] >= series.points[0][0] + GROWTH_WARMUP_MS,
            );
      if (!proc || pts.length < 6) continue;
      const ms = pts[pts.length - 1][0] - pts[0][0];
      const average = (list: readonly (readonly [number, number])[]) =>
        list.reduce((acc, p) => acc + p[1], 0) / list.length;
      const from = average(pts.slice(0, 3));
      const to = average(pts.slice(-3));
      if (
        ms >= GROWTH_SPAN_MS &&
        ((to - from) / ms) * 3_600_000 > GROWTH_PER_HOUR
      ) {
        const minutes = Math.round(ms / 60_000);
        out.push({
          host: m.host,
          who: processName(proc),
          secret: true,
          kind: "warn",
          about: "growth",
          id: proc.id,
          why: `Grew from ${formatRange(from, to)} in the last ${minutes >= 55 ? "hour" : `${minutes} minutes`}.`,
        });
      }
    }
  }
  return out.sort(
    (a, b) => (a.kind === "bad" ? 0 : 1) - (b.kind === "bad" ? 0 : 1),
  );
}
