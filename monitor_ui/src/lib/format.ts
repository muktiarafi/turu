// Formatting, time spans, storage, and clipboard utilities shared across views.

export const fmt = (n: number | null | undefined): string =>
  Number(n ?? 0).toLocaleString();

/** Compact figure ("2.3M") for tight headers and strips. */
export const brief = (n: number | null | undefined): string =>
  Intl.NumberFormat([], {
    notation: "compact",
    maximumFractionDigits: 1,
  }).format(n ?? 0);

export const plural = (n: number, one: string, many = `${one}s`): string =>
  `${fmt(n)} ${n === 1 ? one : many}`;

export const clock = (seconds: number | null | undefined): string =>
  seconds == null
    ? "–"
    : [seconds / 3600, (seconds / 60) % 60, seconds % 60]
        .map((n, i) => String(Math.floor(Math.max(0, n))).padStart(i ? 2 : 1, "0"))
        .join(":");

export const short = (at: number): string =>
  new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

export const exact = (at: number): string =>
  new Date(at).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });

/** Human duration: "under a minute", "24 min", "3 h", "2 d". */
export function span(ms: number): string {
  const m = Math.max(0, Math.floor(ms / 60_000));
  return m < 1
    ? "under a minute"
    : m < 120
      ? `${m} min`
      : m < 2880
        ? `${Math.floor(m / 60)} h`
        : `${Math.floor(m / 1440)} d`;
}

/** Splits "battleon-1234" into `{ base: "battleon", room: "-1234" }` so room numbers can blur in Streamer Mode. */
export function splitMapRoom(map: string | null | undefined): {
  readonly base: string;
  readonly room: string;
} {
  const text = map ?? "";
  const match = text.match(/^(.*?)(-\d+)$/);
  if (match) {
    return { base: match[1], room: match[2] };
  }
  return { base: text || "–", room: "" };
}

export const store = {
  get(key: string): string | null {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  },
  set(key: string, value: string | null): void {
    try {
      if (value == null) localStorage.removeItem(key);
      else localStorage.setItem(key, value);
    } catch {
      // Private browsing / restricted storage
    }
  },
  list(key: string): string[] {
    try {
      const parsed: unknown = JSON.parse(this.get(key) ?? "[]");
      return Array.isArray(parsed)
        ? parsed.filter((v): v is string => typeof v === "string")
        : [];
    } catch {
      return [];
    }
  },
};

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
