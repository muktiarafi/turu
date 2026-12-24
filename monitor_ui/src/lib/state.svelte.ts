// Central reactive store for Turu Monitor & Control:
// SSE state stream, server clock, machine history cache, fleet view/selection,
// streamer mode, toasts, and modal dialog promises.

import { SvelteMap, SvelteSet } from "svelte/reactivity";
import { authHeaders, configureApi, getJson, readEvents } from "./api";
import type { MeasureField } from "./charts";
import { copyText, store } from "./format";
import { computeMachineTrouble } from "./machines";
import {
  appliesTo,
  machineOf,
  nameOf,
  readOnly,
  status as botStatus,
  trouble as botTrouble,
  type BotTrouble,
  type CommandDef,
  type StatusContext,
  type TextFragment,
} from "./model";
import type {
  BotEntry,
  FleetView,
  JournalEntry,
  JournalKind,
  LinkState,
  MachineHistory,
  MachineSnapshot,
  MachineTrouble,
  MonitorState,
  VaultTab,
} from "./types";

const KEY_STORAGE = "turu-monitor-key";
const VIEW_STORAGE = "turu-monitor-view";
const STREAMER_STORAGE = "turu-monitor-streamer";
const MUTED_STORAGE = "turu-monitor-no-gains-off";
const ASK_HOURS_EVERY_MS = 180_000;

export const VIEWS: readonly (readonly [FleetView, string])[] = [
  ["status", "Status"],
  ["accounts", "Accounts"],
  ["totals", "Totals"],
];

export interface ToastItem {
  readonly id: number;
  readonly text: string;
  readonly name: string;
  readonly bad: boolean;
}

export interface AskDialogRequest {
  readonly title: string;
  readonly fragments: readonly TextFragment[];
  readonly okLabel: string;
  readonly danger: boolean;
  readonly resolve: (accepted: boolean) => void;
}

export interface FillFieldOption {
  readonly value: string;
  readonly label: string;
}

export interface FillFieldSpec {
  readonly name: string;
  readonly label: string;
  readonly type: "text" | "checkbox" | "select";
  readonly placeholder?: string;
  readonly required?: boolean;
  readonly pattern?: string;
  readonly maxLength?: number;
  readonly className?: string;
  readonly priv?: boolean;
  readonly defaultValue?: string | boolean;
  readonly options?: readonly FillFieldOption[];
}

export interface FillDialogRequest {
  readonly title: string;
  readonly fragments: readonly TextFragment[];
  readonly fields: readonly FillFieldSpec[];
  readonly okLabel: string;
  readonly resolve: (values: Record<string, string | boolean> | null) => void;
}

function loadSavedView(): FleetView {
  const saved = store.get(VIEW_STORAGE);
  if (saved === "resources") return "totals";
  return VIEWS.some(([id]) => id === saved) ? (saved as FleetView) : "status";
}

class MonitorStore {
  // Connection & server state --------------------------------------------------------------------
  state = $state<MonitorState | null>(null);
  link = $state<LinkState>("connecting");
  key = $state<string>(store.get(KEY_STORAGE) ?? "");
  heard = $state<number>(0);
  since = $state<number>(0);
  nowPerf = $state<number>(performance.now());
  connects = $state<number>(0);
  reconnects = $state<number>(0);
  drops = $state<number>(0);
  lastDrop = $state<number | null>(null);
  lastError = $state<string>("");
  journal = $state<JournalEntry[]>([]);
  streamer = $state<boolean>(store.get(STREAMER_STORAGE) === "1");
  sendingUpdate = $state<boolean>(false);

  // Machine history cache ------------------------------------------------------------------------
  machineHours = new SvelteMap<string, MachineHistory>();
  private machineAsked = new Map<string, number>();

  // Fleet UI state -------------------------------------------------------------------------------
  view = $state<FleetView>(loadSavedView());
  sort = $state<{ readonly column: number; readonly down: boolean } | null>(
    null,
  );
  filter = $state<string>("");
  selecting = $state<boolean>(false);
  picked = new SvelteSet<string>();

  // Per-bot section view preferences (persisted in memory across bot switches) -------------------
  botLook = $state<{
    hours: "1" | "6";
    measure: MeasureField;
    log: "events" | "script" | "debug";
    scriptsTab: "script" | "playlist";
    vaultTab: VaultTab;
  }>({
    hours: "1",
    measure: "kills",
    log: "events",
    scriptsTab: "script",
    vaultTab: "bag",
  });

  // No-gains muting (persisted) ------------------------------------------------------------------
  private mutedNoGains = new SvelteSet<string>(store.list(MUTED_STORAGE));

  // Toasts & dialogs -----------------------------------------------------------------------------
  toasts = $state<ToastItem[]>([]);
  private nextToastId = 1;
  askDialog = $state<AskDialogRequest | null>(null);
  fillDialog = $state<FillDialogRequest | null>(null);
  keyDialogOpen = $state<boolean>(false);
  journalDialogOpen = $state<boolean>(false);

  // SSE internal state ---------------------------------------------------------------------------
  private reading: AbortController | null = null;
  private wakeStream: (() => void) | null = null;
  private serverClock: { now: number; uptime: number } | null = null;
  private streamRunId = 0;
  private clockTimer: ReturnType<typeof setInterval> | null = null;

  constructor() {
    configureApi(
      () => this.key,
      () => {
        if (this.link === "live") this.restartStream();
      },
    );
  }

  // Derived selectors ----------------------------------------------------------------------------
  bots = $derived<readonly BotEntry[]>(this.state?.bots ?? []);
  machines = $derived<readonly MachineSnapshot[]>(this.state?.machines ?? []);
  allowControl = $derived<boolean>(this.state?.allowControl === true);
  hostCapabilities = $derived(this.state?.capabilities ?? null);

  connectedForMs = $derived<number>(
    this.link === "live" && this.since > 0 ? this.nowPerf - this.since : 0,
  );

  statusContext = $derived<StatusContext>({
    state: this.state,
    link: this.link,
    connectedForMs: this.connectedForMs,
    isMuted: (b: BotEntry) => this.isNoGainsMuted(b),
  });

  machineTroubles = $derived<MachineTrouble[]>(
    computeMachineTrouble(this.machines, this.machineHours),
  );

  botNeeds = $derived<readonly (BotTrouble & { readonly bot: BotEntry })[]>(
    this.bots
      .map((bot) => {
        const t = botTrouble(bot, this.statusContext);
        return t ? { ...t, bot } : null;
      })
      .filter(
        (entry): entry is BotTrouble & { readonly bot: BotEntry } =>
          entry !== null,
      )
      .sort((a, b) => (a.kind === "bad" ? 0 : 1) - (b.kind === "bad" ? 0 : 1)),
  );

  troubleCount = $derived<number>(
    this.botNeeds.length + this.machineTroubles.length,
  );

  shownBots = $derived.by<BotEntry[]>(() => {
    const q = this.filter.trim().toLowerCase();
    return this.bots.filter((b) => {
      if (!q) return true;
      const hay = `${machineOf(b)} ${b.label} ${nameOf(b)} ${this.statusOf(b)[0]} ${b.snapshot?.script.name ?? ""} ${b.snapshot?.map ?? ""}`;
      return hay.toLowerCase().includes(q);
    });
  });

  byId(id: string): BotEntry | undefined {
    return this.bots.find((b) => b.id === id);
  }

  statusOf(b: BotEntry) {
    return botStatus(b, this.statusContext);
  }

  readOnlyOf(b: BotEntry): string | null {
    return readOnly(b, this.allowControl);
  }

  chosenFor(command: CommandDef): BotEntry[] {
    const out: BotEntry[] = [];
    for (const id of this.picked) {
      const bot = this.byId(id);
      if (
        bot &&
        appliesTo(command.route, bot, this.hostCapabilities) &&
        !this.readOnlyOf(bot)
      ) {
        out.push(bot);
      }
    }
    return out;
  }

  // No-gains mute --------------------------------------------------------------------------------
  isNoGainsMuted(b: BotEntry): boolean {
    return this.mutedNoGains.has(nameOf(b).toLowerCase());
  }

  setNoGainsMuted(b: BotEntry, on: boolean): void {
    const key = nameOf(b).toLowerCase();
    if (on) this.mutedNoGains.add(key);
    else this.mutedNoGains.delete(key);
    store.set(
      MUTED_STORAGE,
      this.mutedNoGains.size > 0
        ? JSON.stringify([...this.mutedNoGains])
        : null,
    );
  }

  // View / streamer / selection helpers ----------------------------------------------------------
  setStreamer(on: boolean): void {
    this.streamer = on;
    store.set(STREAMER_STORAGE, on ? "1" : null);
  }

  setView(view: FleetView): void {
    this.view = view;
    this.sort = null;
    store.set(VIEW_STORAGE, view);
  }

  toggleSort(column: number): void {
    const current = this.sort;
    if (!current || current.column !== column) {
      this.sort = { column, down: false };
    } else if (!current.down) {
      this.sort = { column, down: true };
    } else {
      this.sort = null;
    }
  }

  setPicked(id: string, on: boolean): void {
    if (on) this.picked.add(id);
    else this.picked.delete(id);
  }

  clearPicked(): void {
    this.picked.clear();
    this.selecting = false;
  }

  prunePicked(): void {
    const liveIds = new Set(this.bots.map((b) => b.id));
    for (const id of [...this.picked]) {
      if (!liveIds.has(id)) this.picked.delete(id);
    }
  }

  // Journal & toasts -----------------------------------------------------------------------------
  note(text: string, name = "", kind: JournalKind = "cmd"): void {
    const next = [...this.journal, { at: Date.now(), text, name, kind }];
    this.journal = next.length > 300 ? next.slice(next.length - 300) : next;
  }

  clearJournal(): void {
    this.journal = [];
  }

  toast(
    text: string,
    { name = "", bad = false }: { name?: string; bad?: boolean } = {},
  ): void {
    const id = this.nextToastId++;
    this.toasts = [...this.toasts, { id, text, name, bad }];
    setTimeout(
      () => {
        this.toasts = this.toasts.filter((item) => item.id !== id);
      },
      bad ? 8000 : 4000,
    );
  }

  async copy(text: string): Promise<void> {
    if (await copyText(text)) {
      this.toast("Copied.");
    } else {
      this.toast(
        "Couldn't copy automatically. Select the text and copy it manually.",
        { bad: true },
      );
    }
  }

  // Modal dialog helpers -------------------------------------------------------------------------
  ask(
    title: string,
    fragments: string | readonly TextFragment[],
    okLabel: string,
    danger = false,
  ): Promise<boolean> {
    if (this.askDialog) return Promise.resolve(false);
    const list: readonly TextFragment[] =
      typeof fragments === "string" ? [{ text: fragments }] : fragments;
    return new Promise((resolve) => {
      this.askDialog = {
        title,
        fragments: list,
        okLabel,
        danger,
        resolve: (accepted) => {
          this.askDialog = null;
          resolve(accepted);
        },
      };
    });
  }

  fill(
    title: string,
    fragments: string | readonly TextFragment[],
    fields: readonly FillFieldSpec[],
    okLabel: string,
  ): Promise<Record<string, string | boolean> | null> {
    if (this.fillDialog) return Promise.resolve(null);
    const list: readonly TextFragment[] =
      typeof fragments === "string" ? [{ text: fragments }] : fragments;
    return new Promise((resolve) => {
      this.fillDialog = {
        title,
        fragments: list,
        fields,
        okLabel,
        resolve: (values) => {
          this.fillDialog = null;
          resolve(values);
        },
      };
    });
  }

  // Machine history polling ----------------------------------------------------------------------
  keepMachineHours(): void {
    const now = Date.now();
    for (const machine of this.machines) {
      if (now - (this.machineAsked.get(machine.host) ?? 0) < ASK_HOURS_EVERY_MS) {
        continue;
      }
      this.machineAsked.set(machine.host, now);
      getJson<MachineHistory>(
        `/api/machines/${encodeURIComponent(machine.host)}/history`,
      ).then(
        (history) => {
          this.machineHours.set(machine.host, history);
        },
        () => {},
      );
    }
  }

  // Auth key & SSE stream ------------------------------------------------------------------------
  setKey(value: string): void {
    this.key = value.trim();
    store.set(KEY_STORAGE, this.key || null);
    this.restartStream();
  }

  private restartStream(): void {
    this.reading?.abort();
    const wake = this.wakeStream;
    this.wakeStream = null;
    wake?.();
  }

  private setLink(to: LinkState, detail = ""): void {
    if (to === "lost") {
      if (this.link !== "lost") {
        if (this.link === "live") this.drops += 1;
        this.lastDrop = Date.now();
        this.lastError = detail;
        const prefix =
          this.link === "live" ? "Connection lost" : "Connection failed";
        this.note(detail ? `${prefix} (${detail})` : prefix, "", "conn");
        this.link = "lost";
      } else if (detail && detail !== this.lastError) {
        this.lastError = detail;
        this.note(`Reconnect failed (${detail})`, "", "conn");
      }
      return;
    }
    if (this.link === to) return;
    if (to === "live") {
      this.since = performance.now();
      if (this.connects > 0) this.reconnects += 1;
      this.connects += 1;
      this.lastError = "";
      this.note(this.connects > 1 ? "Reconnected" : "Connected", "", "conn");
    }
    if (to === "key") {
      this.lastError = "Monitor key rejected";
      this.note("Monitor key needed", "", "conn");
    }
    this.link = to;
  }

  private receiveState(text: string): void {
    let parsed: MonitorState;
    try {
      parsed = JSON.parse(text) as MonitorState;
    } catch {
      return;
    }
    this.state = parsed;
    this.heard = performance.now();
    this.nowPerf = this.heard;
    this.serverClock = { now: parsed.now, uptime: parsed.uptimeSeconds };
    this.prunePicked();
    this.keepMachineHours();
  }

  start(): () => void {
    const runId = ++this.streamRunId;
    this.restartStream();
    if (this.clockTimer != null) {
      clearInterval(this.clockTimer);
    }
    this.clockTimer = setInterval(() => {
      this.nowPerf = performance.now();
      if (this.state && this.link === "live" && this.serverClock) {
        const passed = this.nowPerf - this.heard;
        this.state.now = this.serverClock.now + Math.round(passed);
        this.state.uptimeSeconds =
          this.serverClock.uptime + Math.floor(passed / 1000);
        this.keepMachineHours();
      }
    }, 1000);

    void this.streamLoop(runId);

    return () => {
      if (this.streamRunId === runId) {
        this.streamRunId += 1;
      }
      this.reading?.abort();
      this.reading = null;
      if (this.clockTimer != null) {
        clearInterval(this.clockTimer);
        this.clockTimer = null;
      }
      const wake = this.wakeStream;
      this.wakeStream = null;
      wake?.();
    };
  }

  private waitForWake(delayMs?: number): Promise<void> {
    return new Promise<void>((resolve) => {
      let timer: ReturnType<typeof setTimeout> | null = null;
      const done = () => {
        if (timer != null) {
          clearTimeout(timer);
          timer = null;
        }
        if (this.wakeStream === done) {
          this.wakeStream = null;
        }
        resolve();
      };
      this.wakeStream = done;
      if (delayMs != null) {
        timer = setTimeout(done, delayMs);
      }
    });
  }

  private async streamLoop(runId: number): Promise<void> {
    for (let tries = 0; this.streamRunId === runId; ) {
      const mine = (this.reading = new AbortController());
      let errText = "";
      try {
        const response = await fetch("/api/events", {
          headers: authHeaders(),
          cache: "no-store",
          signal: mine.signal,
        });
        if (this.streamRunId !== runId) return;
        if (mine.signal.aborted) continue;
        if (response.status === 401) {
          this.setLink("key");
          await this.waitForWake();
          continue;
        }
        if (!response.ok || !response.body) {
          throw new Error(`HTTP ${response.status}`);
        }
        this.setLink("live");
        tries = 0;
        await readEvents(response, "state", (data) => {
          if (this.streamRunId === runId) this.receiveState(data);
        });
      } catch (err) {
        errText = err instanceof Error ? err.message : "";
      }
      if (this.streamRunId !== runId) return;
      if (mine.signal.aborted) continue;
      this.setLink("lost", errText);
      const delay = Math.min(10_000, 1000 * 2 ** tries++);
      await this.waitForWake(delay);
    }
  }
}

export const monitor = new MonitorStore();
