// Hash router for Turu Monitor & Control:
//   #/                   the bots
//   #/launch             saved accounts and groups launcher
//   #/queue              Army Queue
//   #/butler             Butler
//   #/machines           the machines
//   #/bot/<id>/<section> a bot, beside the bots on a wide screen
//   #key=<key>           a pairing link from Turu (stored and stripped from the URL)

import { store } from "./format";
import { isSection } from "./model";
import type { BotSection, FleetPage, Place } from "./types";

const SECTION_KEY = "turu-monitor-section";
const FLEET_PAGES = new Set<string>([
  "bots",
  "launch",
  "queue",
  "butler",
  "machines",
]);

export function decodeSegment(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

export function parseHash(hash: string): {
  readonly linkedKey: string | null;
  readonly place: Place;
} {
  const linked = hash.match(/^#key=([^&/]+)/);
  if (linked) {
    return {
      linkedKey: decodeSegment(linked[1]),
      place: { page: "bots" },
    };
  }
  const [, page, id, section] = hash.split("/");
  if (page === "bot" && id) {
    return {
      linkedKey: null,
      place: {
        page: "bot",
        id: decodeSegment(id),
        section: isSection(section) ? section : "overview",
      },
    };
  }
  const fleetPage: FleetPage =
    page && FLEET_PAGES.has(page) ? (page as FleetPage) : "bots";
  return { linkedKey: null, place: { page: fleetPage } };
}

export function formatPlace(place: Place): string {
  if (place.page === "bot") {
    return `#/bot/${encodeURIComponent(place.id)}/${place.section}`;
  }
  return place.page === "bots" ? "#/" : `#/${place.page}`;
}

export type BeforeLeaveGuard = (
  from: Place,
  to: Place,
) => Promise<boolean> | boolean;

class RouterStore {
  place = $state<Place>({ page: "bots" });
  listScrollTop = 0;

  private beforeLeaveGuards = new Set<BeforeLeaveGuard>();
  private onKeyExtracted: ((key: string) => void) | null = null;
  private onPopStateExtra: (() => void) | null = null;
  private onArriveCallback: ((to: Place, from: Place) => void) | null = null;

  registerBeforeLeave(guard: BeforeLeaveGuard): () => void {
    this.beforeLeaveGuards.add(guard);
    return () => this.beforeLeaveGuards.delete(guard);
  }

  init(opts: {
    onKey: (key: string) => void;
    onArrive?: (to: Place, from: Place) => void;
    onPopState?: () => void;
  }): () => void {
    this.onKeyExtracted = opts.onKey;
    this.onArriveCallback = opts.onArrive ?? null;
    this.onPopStateExtra = opts.onPopState ?? null;
    this.readCurrentLocation();

    const handlePop = () => {
      this.onPopStateExtra?.();
      const from = this.place;
      this.readCurrentLocation();
      if (formatPlace(this.place) !== formatPlace(from)) {
        this.arrive(this.place, from);
      }
    };
    window.addEventListener("popstate", handlePop);
    return () => window.removeEventListener("popstate", handlePop);
  }

  private readCurrentLocation(): void {
    const parsed = parseHash(location.hash);
    if (parsed.linkedKey != null) {
      this.onKeyExtracted?.(parsed.linkedKey);
      history.replaceState(null, "", location.pathname + location.search);
    }
    this.place = parsed.place;
  }

  async go(to: Place): Promise<boolean> {
    const from = this.place;
    for (const guard of this.beforeLeaveGuards) {
      const allowed = await guard(from, to);
      if (!allowed) return false;
    }
    const within = from.page === "bot" && to.page === "bot";
    const historyState = history.state as { opened?: boolean } | null;
    if (from.page === "bot" && to.page === "bots" && historyState?.opened) {
      history.back();
      this.arrive(to, from);
      return true;
    }
    if (within) {
      history.replaceState(history.state, "", formatPlace(to));
    } else {
      history.pushState(
        { opened: to.page === "bot" && from.page === "bots" },
        "",
        formatPlace(to),
      );
    }
    this.arrive(to, from);
    return true;
  }

  private arrive(to: Place, from: Place): void {
    this.place = to;
    if (to.page === "bot") {
      store.set(SECTION_KEY, to.section);
    }
    this.onArriveCallback?.(to, from);
  }

  openBot(id: string, section?: BotSection): Promise<boolean> {
    const saved = store.get(SECTION_KEY);
    const fallback: BotSection = isSection(saved ?? undefined)
      ? (saved as BotSection)
      : "overview";
    const targetSection: BotSection =
      section ?? (this.place.page === "bot" ? this.place.section : fallback);
    return this.go({ page: "bot", id, section: targetSection });
  }

  closeBot(): Promise<boolean> {
    return this.go({ page: "bots" });
  }
}

export const router = new RouterStore();
