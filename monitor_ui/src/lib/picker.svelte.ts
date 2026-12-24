// Reactive store for the shared Search Scripts picker (single bot, bulk selection,
// Scheduler playlist, and Army Queue step/member script selection).

import { SvelteMap } from "svelte/reactivity";
import { botPath, getJson, postHost } from "./api";
import { commands, usedDefaults } from "./commands.svelte";
import {
  appliesTo,
  can,
  LOAD,
  machineOf,
  scriptRuns,
  START,
  type TextFragment,
} from "./model";
import {
  cleanStringList,
  normalizeScriptRow,
  parseScriptTime,
  PICKER_PAGE,
  scriptLoadRoute,
  scriptTitle,
} from "./pickerHelpers";
import { router } from "./router.svelte";
import { shouldConfigureOptions, tidyScriptOptions } from "./scriptOptions";
import { scriptOptions } from "./scriptOptions.svelte";
import { monitor } from "./state.svelte";
import type {
  BotEntry,
  PickerSort,
  PickerStatusFilter,
  ScriptInfoReply,
  ScriptListItem,
  ScriptOptionsReply,
  ScriptSearchReply,
} from "./types";

export interface CustomPickerOptions {
  readonly section?: "fleet" | "scripts";
  readonly forFragments: readonly TextFragment[];
  readonly actionLabel?: string;
  readonly botId?: string | null;
  readonly onPick: (script: ScriptListItem) => Promise<void> | void;
}

export interface PickerSession {
  readonly ids: readonly string[];
  readonly many: boolean;
  readonly section: "fleet" | "scripts";
  readonly custom?: {
    readonly forFragments: readonly TextFragment[];
    readonly actionLabel: string;
    readonly botId: string | null;
    readonly onPick: (script: ScriptListItem) => Promise<void> | void;
  };
  from: string | null | undefined;
  rows: ScriptListItem[] | null;
  matched: number;
  fetched: number;
  categories: string[];
  ended: boolean;
  more: boolean;
  searching: boolean;
  failed: string;
  failedMore: boolean;
  chosen: ScriptListItem | null;
  readonly details: SvelteMap<string, ScriptInfoReply | null>;
  question: "load" | "start" | null;
  sending: "load" | "start" | "choose" | null;
  sendingAt: number | null;
  problem: string;
  refreshing: boolean;
  stale: string;
  scrollResetTick: number;
}

class PickerStore {
  session = $state<PickerSession | null>(null);

  // Filter / sort state: sort persists across opens, filters reset each time.
  q = $state<string>("");
  status = $state<PickerStatusFilter>("");
  category = $state<string>("");
  sort = $state<PickerSort>("name");

  private asked = 0;
  private searchController: AbortController | null = null;
  private infoControllers = new Map<string, AbortController>();

  isOpen = $derived<boolean>(this.session !== null);

  targets = $derived.by<BotEntry[]>(() => {
    const s = this.session;
    if (!s) return [];
    if (s.custom) {
      if (!s.custom.botId) return [];
      const b = monitor.byId(s.custom.botId);
      return b ? [b] : [];
    }
    const here = s.ids
      .map((id) => monitor.byId(id))
      .filter((b): b is BotEntry => b !== undefined);
    const able = s.many
      ? here.filter(
          (b) =>
            appliesTo(LOAD.route, b, monitor.hostCapabilities) &&
            !monitor.readOnlyOf(b),
        )
      : here;
    return able.length > 0 ? able : here;
  });

  /** The bot whose machine answers `/scripts/*`, or `null` for the host's own repository. */
  sourceId = $derived.by<string | null>(() => {
    const s = this.session;
    if (!s) return null;
    if (s.custom) return s.custom.botId;
    return this.targets.find((b) => b.online)?.id ?? s.ids[0] ?? null;
  });

  machines = $derived<string[]>([
    ...new Set(this.targets.map(machineOf)),
  ]);

  hasMore = $derived<boolean>(
    Boolean(
      this.session?.rows &&
        !this.session.ended &&
        this.session.rows.length < this.session.matched,
    ),
  );

  private apiFor(from: string | null, route: string): string {
    return from ? botPath(from, route) : `/api/host${route}`;
  }

  private resetFilters(): void {
    this.q = "";
    this.status = "";
    this.category = "";
  }

  private abortRequests(): void {
    this.asked += 1;
    if (this.searchController) {
      this.searchController.abort();
      this.searchController = null;
    }
    for (const ac of this.infoControllers.values()) {
      ac.abort();
    }
    this.infoControllers.clear();
  }

  private makeSession(init: {
    ids: readonly string[];
    many: boolean;
    section: "fleet" | "scripts";
    custom?: PickerSession["custom"];
  }): PickerSession {
    return {
      ids: init.ids,
      many: init.many,
      section: init.section,
      custom: init.custom,
      from: undefined,
      rows: null,
      matched: 0,
      fetched: 0,
      categories: [],
      ended: false,
      more: false,
      searching: false,
      failed: "",
      failedMore: false,
      chosen: null,
      details: new SvelteMap<string, ScriptInfoReply | null>(),
      question: null,
      sending: null,
      sendingAt: null,
      problem: "",
      refreshing: false,
      stale: "",
      scrollResetTick: 0,
    };
  }

  private pushPickerHistory(): void {
    if (typeof history !== "undefined") {
      const prev =
        history.state && typeof history.state === "object"
          ? (history.state as Record<string, unknown>)
          : {};
      history.pushState({ ...prev, picker: true }, "");
    }
  }

  /** Prompts to discard unsaved Script Options if the open bot is targeted, then opens the picker. */
  async openForBots(ids: readonly string[], many = false): Promise<void> {
    if (this.session || ids.length === 0) return;
    if (
      router.place.page === "bot" &&
      ids.includes(router.place.id) &&
      scriptOptions.unsavedFor(router.place.id)
    ) {
      const ok = await monitor.ask(
        "Discard unsaved Script Options?",
        "Your Script Options changes haven't been saved yet.",
        "Discard",
        true,
      );
      if (!ok) return;
      scriptOptions.discard();
    }
    if (this.session) return;
    this.resetFilters();
    this.session = this.makeSession({
      ids: [...ids],
      many,
      section: many ? "fleet" : "scripts",
    });
    this.pushPickerHistory();
    void this.search(false);
  }

  /** Opens Search Scripts to pick a single script for a playlist or Army Queue step. */
  openCustom(opts: CustomPickerOptions): void {
    if (this.session) return;
    this.resetFilters();
    const botId = opts.botId ?? null;
    this.session = this.makeSession({
      ids: botId ? [botId] : [],
      many: false,
      section: opts.section ?? "fleet",
      custom: {
        forFragments: opts.forFragments,
        actionLabel: opts.actionLabel ?? "Choose script",
        botId,
        onPick: opts.onPick,
      },
    });
    this.pushPickerHistory();
    void this.search(false);
  }

  /** Called when `<dialog>` closes (or programmatically when closing the picker). */
  closed(): void {
    if (!this.session) return;
    this.session = null;
    this.abortRequests();
    if (typeof history !== "undefined") {
      const state = history.state as { picker?: boolean } | null;
      if (state?.picker) {
        history.back();
      }
    }
  }

  /** Closes the picker session (which lets `<dialog>` close and sync history). */
  close(): void {
    this.closed();
  }

  /** Handles browser Back/Forward so Back closes the picker and Forward never resurrects it. */
  handlePopState(): void {
    if (typeof history === "undefined") return;
    const state = history.state as { picker?: boolean } | null;
    if (this.session && !state?.picker) {
      this.session = null;
      this.abortRequests();
    } else if (!this.session && state?.picker) {
      history.back();
    }
  }

  setQuery(value: string): void {
    if (this.q === value) return;
    this.q = value;
    void this.search(false);
  }

  setStatus(value: PickerStatusFilter): void {
    if (this.status === value) return;
    this.status = value;
    void this.search(false);
  }

  setCategory(value: string): void {
    if (this.category === value) return;
    this.category = value;
    void this.search(false);
  }

  setSort(value: PickerSort): void {
    if (this.sort === value) return;
    this.sort = value;
    void this.search(false);
  }

  clearFilters(): void {
    this.resetFilters();
    void this.search(false);
  }

  async search(more = false): Promise<void> {
    const at = this.session;
    if (!at) return;
    const from = this.sourceId;

    // Another bot's machine answers now: start over.
    if (at.from !== from) {
      more = false;
      at.details.clear();
      for (const ac of this.infoControllers.values()) ac.abort();
      this.infoControllers.clear();
      if (at.from !== undefined && at.chosen) {
        void this.inform(at.chosen);
      }
    }
    at.from = from;

    if (this.searchController) {
      this.searchController.abort();
    }
    const controller = new AbortController();
    this.searchController = controller;
    const mine = ++this.asked;

    const query = new URLSearchParams({
      details: "1",
      limit: String(PICKER_PAGE),
      offset: String(more && at.rows ? at.rows.length : 0),
      sort: this.sort,
    });
    if (this.q) query.set("q", this.q);
    if (this.status) query.set("status", this.status);
    if (this.category) query.set("category", this.category);

    at.more = more;
    at.searching = true;

    try {
      const found = await getJson<ScriptSearchReply>(
        this.apiFor(from, `/scripts/search?${query}`),
        controller.signal,
      );
      if (mine !== this.asked || this.session !== at) return;

      const parsedRows = (Array.isArray(found.scripts) ? found.scripts : [])
        .map(normalizeScriptRow)
        .filter((r): r is ScriptListItem => r !== null);
      const had = new Set(more && at.rows ? at.rows.map((s) => s.path) : []);
      const uniqueNew: ScriptListItem[] = [];
      for (const row of parsedRows) {
        if (had.has(row.path)) continue;
        had.add(row.path);
        uniqueNew.push(row);
      }
      at.rows = more && at.rows ? [...at.rows, ...uniqueNew] : uniqueNew;
      at.ended = uniqueNew.length === 0;
      at.matched =
        typeof found.matched === "number" && Number.isFinite(found.matched)
          ? found.matched
          : uniqueNew.length;
      at.fetched = parseScriptTime(found.fetched);
      at.categories = [
        ...new Set(cleanStringList(found.categories).filter((c) => c.length > 0)),
      ];
      at.failed = "";
      if (!more) {
        if (
          at.chosen &&
          !uniqueNew.some((s) => s.path === at.chosen?.path) &&
          !at.sending
        ) {
          this.choose(null);
        }
        at.scrollResetTick += 1;
      }
    } catch (err) {
      if (mine !== this.asked || this.session !== at) return;
      at.failed = err instanceof Error ? err.message : String(err);
      at.failedMore = more;
    } finally {
      if (this.searchController === controller) {
        this.searchController = null;
      }
      if (mine === this.asked && this.session === at) {
        at.searching = false;
        at.more = false;
      }
    }
  }

  choose(script: ScriptListItem | null): void {
    const at = this.session;
    if (!at) return;
    at.chosen = script;
    at.question = null;
    at.problem = "";
    if (script) {
      void this.inform(script);
    }
  }

  async inform(script: ScriptListItem): Promise<void> {
    const at = this.session;
    if (!at || at.details.has(script.path)) return;
    const controller = new AbortController();
    this.infoControllers.get(script.path)?.abort();
    this.infoControllers.set(script.path, controller);
    at.details.set(script.path, null);
    try {
      const read = await getJson<ScriptInfoReply>(
        this.apiFor(this.sourceId, `/scripts/info?path=${encodeURIComponent(script.path)}`),
        controller.signal,
      );
      if (
        this.session === at &&
        this.infoControllers.get(script.path) === controller
      ) {
        at.details.set(script.path, read);
      }
    } catch {
      if (
        this.session === at &&
        this.infoControllers.get(script.path) === controller
      ) {
        at.details.delete(script.path);
      }
    } finally {
      if (this.infoControllers.get(script.path) === controller) {
        this.infoControllers.delete(script.path);
      }
    }
  }

  async refresh(): Promise<void> {
    const at = this.session;
    if (!at || at.refreshing) return;
    at.refreshing = true;
    at.stale = "";
    const from = this.sourceId;
    let reply = null;
    try {
      reply = from
        ? await commands.send(from, "/scripts/refresh", undefined, true)
        : await postHost("/api/host/scripts/refresh");
    } catch (err) {
      at.stale = err instanceof Error ? err.message : String(err);
    }
    at.refreshing = false;
    if (this.session !== at) return;
    if (!reply) {
      at.stale ||= "Already refreshing.";
    } else {
      at.details.clear();
      for (const ac of this.infoControllers.values()) ac.abort();
      this.infoControllers.clear();
      if (at.chosen) void this.inform(at.chosen);
      void this.search(false);
    }
  }

  busyTargets(what: "load" | "start"): BotEntry[] {
    return this.targets.filter(
      (b) =>
        scriptRuns(b) ||
        (what === "start" && b.online && Boolean(b.snapshot?.auto)),
    );
  }

  cannotReason(): string {
    const at = this.session;
    if (!at) return "";
    if (at.custom) {
      if (at.custom.botId) {
        const b = monitor.byId(at.custom.botId);
        if (!b) return "It's gone: its tab closed, or its Turu started again.";
        if (!b.online) {
          return "It's offline. Scripts can only be added while it runs.";
        }
        return monitor.readOnlyOf(b) ?? "";
      }
      if (!monitor.allowControl) {
        return "Control is off. Turn on Allow Control in Turu: Options › Application › Monitor & Control.";
      }
      return "";
    }
    const list = this.targets;
    if (list.length === 0) {
      return "This bot is no longer available (tab closed or restarted).";
    }
    if (at.many) {
      if (
        list.some(
          (b) =>
            appliesTo(LOAD.route, b, monitor.hostCapabilities) &&
            !monitor.readOnlyOf(b),
        )
      ) {
        return "";
      }
      return list.every((b) => monitor.readOnlyOf(b) !== null)
        ? (monitor.readOnlyOf(list[0]) ?? "")
        : "None of the selected bots can load a script right now (offline or closed).";
    }
    const [b] = list;
    const ro = monitor.readOnlyOf(b);
    if (ro) return ro;
    if (!b.online) {
      return "This bot is offline. Scripts can only be loaded while it's running.";
    }
    if (!can(b, "scriptLoad", monitor.hostCapabilities)) {
      return "This bot is running an older version of Turu that doesn't support remote script loading.";
    }
    return "";
  }

  cancelQuestion(): "load" | "start" | null {
    const at = this.session;
    if (!at || !at.question) return null;
    const was = at.question;
    at.question = null;
    return was;
  }

  async pickCustom(): Promise<void> {
    const at = this.session;
    if (!at?.custom || !at.chosen || at.sending) return;
    at.problem = "";
    at.sending = "choose";
    at.sendingAt = performance.now();
    try {
      await at.custom.onPick(at.chosen);
      at.sending = null;
      at.sendingAt = null;
      if (this.session === at) this.close();
    } catch (err) {
      at.sending = null;
      at.sendingAt = null;
      if (this.session === at) {
        at.problem =
          err instanceof Error && err.message
            ? err.message
            : "Couldn't pick that script.";
      }
    }
  }

  async go(what: "load" | "start", sure = false): Promise<void> {
    const at = this.session;
    if (!at || !at.chosen || at.sending) return;
    const { path } = at.chosen;
    const name = scriptTitle(at.chosen);
    const stops = new Set(this.busyTargets(what).map((b) => b.id));
    if (stops.size > 0 && !sure) {
      at.question = what;
      at.problem = "";
      return;
    }

    const payload = what === "start" ? { path, download: true } : undefined;
    if (at.many) {
      const to = this.targets.map((b) => b.id);
      this.close();
      void commands.each(
        {
          label: `${what === "start" ? "Load and start" : "Load"} ${name}`,
          route: LOAD.route,
          look: "",
        },
        to.map((id) => ({
          id,
          route: scriptLoadRoute(what, path, stops.has(id)),
          payload,
        })),
      );
      return;
    }

    const [id] = at.ids;
    const targetBot = monitor.byId(id);
    at.question = null;
    at.problem = "";
    at.sending = what;
    at.sendingAt = performance.now();

    // Match desktop & Android flow: on single-bot "Load and start", load first and check if the
    // script needs its Script Options dialog before starting.
    if (
      what === "start" &&
      targetBot &&
      can(targetBot, "scriptOptions", monitor.hostCapabilities)
    ) {
      let loaded = null;
      try {
        loaded = await commands.send(
          id,
          scriptLoadRoute("load", path, stops.has(id)),
          undefined,
          true,
        );
      } catch (err) {
        at.problem = err instanceof Error ? err.message : String(err);
      }
      if (!loaded) {
        at.sending = null;
        at.sendingAt = null;
        if (this.session === at) {
          at.problem ||=
            "Another script is already loading on this bot. Wait for it to finish and try again.";
        } else if (at.problem) {
          commands.say(id, `Couldn't load ${name}: ${at.problem}`, true);
        }
        return;
      }

      scriptOptions.replaced(id);
      let opts: ScriptOptionsReply | null = null;
      let needsConfig = false;
      try {
        opts = tidyScriptOptions(
          await getJson<ScriptOptionsReply>(botPath(id, "/script/options")),
        );
        needsConfig = shouldConfigureOptions(opts);
      } catch {
        // Fall through to direct start.
      }
      if (needsConfig && opts) {
        at.sending = null;
        at.sendingAt = null;
        const latest = monitor.byId(id);
        if (this.session === at && latest?.online) {
          this.close();
          scriptOptions.openStartOptions(latest, {
            preloaded: opts,
            label: name,
            stop: stops.has(id),
          });
        }
        return;
      }

      let started = null;
      try {
        started = await commands.send(
          id,
          stops.has(id) ? `${START.route}?stop=1` : START.route,
          undefined,
          true,
        );
      } catch (err) {
        at.problem = err instanceof Error ? err.message : String(err);
      }
      at.sending = null;
      at.sendingAt = null;
      if (started) {
        if (this.session === at) this.close();
        commands.say(
          id,
          usedDefaults(started)
            ? `Started ${name} with default Script Options (none were saved).`
            : `Started ${name}.`,
        );
      } else if (this.session === at) {
        at.problem ||= "Couldn't start script.";
      } else if (at.problem) {
        commands.say(id, `Couldn't start ${name}: ${at.problem}`, true);
      }
      return;
    }

    let reply = null;
    try {
      reply = await commands.send(
        id,
        scriptLoadRoute(what, path, stops.has(id)),
        payload,
        true,
      );
    } catch (err) {
      at.problem = err instanceof Error ? err.message : String(err);
    }
    at.sending = null;
    at.sendingAt = null;
    if (reply) {
      scriptOptions.replaced(id);
      if (this.session === at) this.close();
      commands.say(
        id,
        what !== "start"
          ? `Loaded ${name}.`
          : usedDefaults(reply)
            ? `Started ${name} with default Script Options (none were saved).`
            : `Started ${name}.`,
      );
    } else if (this.session === at) {
      at.problem ||=
        "Another script is already loading on this bot. Wait for it to finish and try again.";
    } else if (at.problem) {
      commands.say(id, `Couldn't load ${name}: ${at.problem}`, true);
    }
  }
}

export const picker = new PickerStore();
