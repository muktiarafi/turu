// Reactive browser Notifications store: preferences, permission/HTTPS checks,
// service worker click-to-focus bridge, live news scanning, and per-bot mute controls.

import { commanded } from "./api";
import { store } from "./format";
import { answersLate, nameOf } from "./model";
import {
  compose,
  prefOf,
  setPref,
  support,
  tidyPrefs,
  wanted,
  watcher,
  type DropsPreference,
  type NotificationKind,
  type NotificationPrefs,
  type NotificationSupportResult,
} from "./news";
import { monitor } from "./state.svelte";
import type { BotEntry } from "./types";

const PREFS_KEY = "turu-monitor-notify";
/** Events caused by commands sent from this page within this window don't re-notify. */
const OWN_DOING_MS = 30_000;
const OWN_SUPPRESSED_EVENTS = new Set([
  "scriptStopped",
  "logout",
  "relogin",
  "connectionLost",
]);

function readSavedPrefs(): NotificationPrefs {
  try {
    return tidyPrefs(JSON.parse(store.get(PREFS_KEY) ?? "{}"));
  } catch {
    return tidyPrefs({});
  }
}

function readSupport(): NotificationSupportResult {
  const nav = navigator as Navigator & { standalone?: boolean };
  const ua = nav.userAgent ?? "";
  const apple =
    /iP(hone|ad|od)/.test(ua) ||
    (/Macintosh/.test(ua) && (nav.maxTouchPoints ?? 0) > 1);
  const standalone =
    nav.standalone === true ||
    window.matchMedia?.("(display-mode: standalone)").matches === true;
  const api = "Notification" in window;
  return support({
    secure: window.isSecureContext,
    api,
    permission: api ? window.Notification.permission : "denied",
    port: location.port,
    apple,
    standalone,
  });
}

class NotifyStore {
  // Replace `prefs` cleanly on writes because `prefs.bots` uses `Object.create(null)`.
  prefs = $state<NotificationPrefs>(readSavedPrefs());
  dialogOpen = $state<boolean>(false);
  asking = $state<boolean>(false);
  said = $state<string>("");
  private envVersion = $state<number>(0);

  private watch = watcher();
  private loose = new Set<Notification>();
  private onNavigate: (botId: string | null) => void = () => {};

  supportInfo = $derived.by<NotificationSupportResult>(() => {
    void this.envVersion;
    return readSupport();
  });

  telling = $derived.by<boolean>(() => {
    void this.envVersion;
    return (
      this.prefs.on &&
      this.supportInfo.can &&
      typeof Notification !== "undefined" &&
      Notification.permission === "granted"
    );
  });

  usesWatchList = $derived<boolean>(
    this.prefs.tell.drops === "list" ||
      Object.values(this.prefs.bots).some((p) => p.own?.drops === "list"),
  );

  init(onNavigate: (botId: string | null) => void): () => void {
    this.onNavigate = onNavigate;
    const onStorage = (event: StorageEvent) => {
      if (event.key === PREFS_KEY) {
        this.prefs = readSavedPrefs();
      }
    };
    const onSwMessage = (event: MessageEvent) => {
      const data = event.data as { bot?: unknown } | null | undefined;
      const bot = data?.bot;
      if (bot === null || typeof bot === "string") {
        this.onNavigate(bot);
      }
    };
    window.addEventListener("storage", onStorage);
    navigator.serviceWorker?.addEventListener("message", onSwMessage);
    if (this.telling) {
      void this.ensureWorker().catch(() => {});
    }
    return () => {
      window.removeEventListener("storage", onStorage);
      navigator.serviceWorker?.removeEventListener("message", onSwMessage);
    };
  }

  private persist(next: NotificationPrefs): void {
    const clean = tidyPrefs(next);
    this.prefs = clean;
    store.set(PREFS_KEY, JSON.stringify(clean));
  }

  private async ensureWorker(): Promise<ServiceWorkerRegistration | null> {
    if (!navigator.serviceWorker) return null;
    const existing = await navigator.serviceWorker.getRegistration();
    if (existing?.active) return existing;
    await navigator.serviceWorker.register("/sw.js");
    return navigator.serviceWorker.ready;
  }

  private async showNotification(
    {
      title,
      body,
      tag,
    }: { readonly title: string; readonly body: string; readonly tag: string },
    bot: string | null | false,
  ): Promise<void> {
    const options: NotificationOptions = {
      body,
      tag,
      icon: "/assets/icon-192.png",
      data: {
        bot,
        url:
          bot === false
            ? "/"
            : bot == null
              ? "/#/machines"
              : `/#/bot/${encodeURIComponent(bot)}/log`,
      },
    };
    const registered = await this.ensureWorker().catch(() => null);
    if (registered) {
      await registered.showNotification(title, options);
      return;
    }
    const shown = new Notification(title, options);
    shown.onclick = () => {
      window.focus();
      if (bot !== false) this.onNavigate(bot);
      shown.close();
    };
    shown.onclose = () => {
      this.loose.delete(shown);
    };
    this.loose.add(shown);
  }

  /** Scans the latest state (even while notifications are off so old events never replay). */
  tell(): void {
    const state = monitor.state;
    if (!state || monitor.link !== "live") return;
    const at = performance.now();
    const batches = this.watch.scan(state, at, {
      machines: monitor.machineTroubles,
      late: (b) =>
        answersLate(
          b as BotEntry,
          state,
          monitor.link,
          monitor.connectedForMs,
        ),
    });
    if (!this.telling) return;
    for (const batch of batches) {
      const bot = batch.bot as BotEntry | null;
      const name = bot ? nameOf(bot) : null;
      const own =
        bot != null &&
        at - (commanded.get(bot.id) ?? -Infinity) < OWN_DOING_MS;
      const left = batch.items.filter(
        (item) =>
          wanted(this.prefs, name, item) &&
          !(own && OWN_SUPPRESSED_EVENTS.has(item.event)) &&
          !(item.kind === "gains" && bot != null && monitor.isNoGainsMuted(bot)),
      );
      if (left.length > 0) {
        void this.showNotification(
          compose(name, left, monitor.streamer),
          bot?.id ?? null,
        ).catch((err) => {
          const message = err instanceof Error ? err.message : String(err);
          monitor.note(`A notification couldn't be shown: ${message}`, "", "err");
        });
      }
    }
  }

  /** Closes visible notifications when Streamer Mode turns on so names don't linger. */
  async hide(): Promise<void> {
    for (const shown of this.loose) shown.close();
    this.loose.clear();
    const registered = await navigator.serviceWorker
      ?.getRegistration()
      .catch(() => null);
    const active = (await registered?.getNotifications?.().catch(() => [])) ?? [];
    for (const shown of active) shown.close();
  }

  openPanel(): void {
    this.said = "";
    this.envVersion += 1;
    this.dialogOpen = true;
  }

  closePanel(): void {
    this.dialogOpen = false;
  }

  async toggleEnabled(on: boolean): Promise<void> {
    if (this.asking) return;
    if (!on) {
      this.said = "";
      this.persist({ ...this.prefs, on: false });
      return;
    }
    this.said = "";
    this.envVersion += 1;
    if (typeof Notification === "undefined") return;
    if (Notification.permission !== "granted") {
      this.asking = true;
      const answer = await Notification.requestPermission().catch(
        () => "default" as NotificationPermission,
      );
      this.asking = false;
      this.envVersion += 1;
      if (answer !== "granted") {
        this.said =
          answer === "default"
            ? "Notification permission was dismissed. Toggle it on again to re-prompt."
            : "";
        return;
      }
    }
    this.persist({ ...this.prefs, on: true });
    this.envVersion += 1;
    await this.ensureWorker().catch((err) => {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(
        `Notifications: the service worker didn't start: ${message}`,
        "",
        "err",
      );
    });
  }

  async sendTest(): Promise<void> {
    this.said = "";
    try {
      await this.showNotification(
        {
          title: "Turu",
          body: "Notifications are working on this device.",
          tag: `test ${Date.now()}`,
        },
        false,
      );
      this.said =
        "Test notification sent. If you don't see it, check your OS notification settings and Do Not Disturb / Focus mode.";
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      this.said = `Couldn't send notification: ${message}`;
    }
  }

  setItems(value: string): void {
    this.persist({ ...this.prefs, items: value });
  }

  setTellBoolean(
    kind: Exclude<NotificationKind, "drops">,
    checked: boolean,
    who?: string,
  ): void {
    const next = tidyPrefs(this.prefs);
    const target = who == null ? next.tell : prefOf(next, who)?.own;
    if (!target) return;
    target[kind] = checked;
    this.persist(next);
  }

  setTellDrops(value: DropsPreference, who?: string): void {
    const next = tidyPrefs(this.prefs);
    const target = who == null ? next.tell : prefOf(next, who)?.own;
    if (!target) return;
    target.drops = value;
    this.persist(next);
  }

  setBotMode(who: string, mode: "same" | "own" | "none"): void {
    const next = tidyPrefs(this.prefs);
    if (mode === "none") {
      setPref(next, who, { muted: true });
    } else if (mode === "own") {
      setPref(next, who, {
        muted: false,
        own: prefOf(next, who)?.own ?? { ...next.tell },
      });
    } else {
      setPref(next, who, { muted: false, own: null });
    }
    this.persist(next);
  }

  isQuiet(bot: BotEntry): boolean {
    return Boolean(prefOf(this.prefs, nameOf(bot))?.muted);
  }

  toggleQuiet(bot: BotEntry): void {
    const mute = !this.isQuiet(bot);
    const next = tidyPrefs(this.prefs);
    setPref(next, nameOf(bot), { muted: mute });
    this.persist(next);
    monitor.toast(
      mute ? "Notifications muted." : "Notifications unmuted.",
      { name: nameOf(bot) },
    );
  }
}

export const notify = new NotifyStore();
