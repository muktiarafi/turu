// Reactive store for Launch (`/api/host/accounts`) shared with Quick Select's saved groups.

import { SvelteMap, SvelteSet } from "svelte/reactivity";
import { getJson, postHost } from "./api";
import { tidyHostAccounts, tidyLaunchReply } from "./fleetViews";
import { plural } from "./format";
import type { TextFragment } from "./model";
import { monitor } from "./state.svelte";
import type {
  HostAccountsReply,
  SavedAccount,
  SavedGroup,
} from "./types";

const READ_EVERY_MS = 15_000;

export interface LaunchRowNote {
  readonly fragments: readonly TextFragment[];
  readonly bad: boolean;
  readonly until: number;
}

class LaunchStore {
  data = $state<HostAccountsReply | null>(null);
  reading = $state<boolean>(false);
  failed = $state<string>("");
  filter = $state<string>("");
  launching = new SvelteSet<string>();
  private notes = new SvelteMap<string, LaunchRowNote>();

  private readAt = 0;
  private controller: AbortController | null = null;
  private readSeq = 0;

  savedGroups = $derived<readonly SavedGroup[]>(this.data?.groups ?? []);
  savedAccounts = $derived<readonly SavedAccount[]>(this.data?.accounts ?? []);

  noteFor(key: string): LaunchRowNote | null {
    const entry = this.notes.get(key);
    if (!entry) return null;
    if (monitor.nowPerf > entry.until) return null;
    return entry;
  }

  private sayRow(
    key: string,
    fragments: string | readonly TextFragment[],
    bad = false,
  ): void {
    const list: readonly TextFragment[] =
      typeof fragments === "string" ? [{ text: fragments }] : fragments;
    this.notes.set(key, {
      fragments: list,
      bad,
      until: performance.now() + (bad ? 15_000 : 8_000),
    });
  }

  keepAccounts(force = false): void {
    if (!monitor.state || !monitor.hostCapabilities?.canLaunchAccounts) return;
    if (
      !force &&
      (this.reading ||
        Boolean(this.failed) ||
        (this.data != null && performance.now() - this.readAt < READ_EVERY_MS))
    ) {
      return;
    }
    if (force) {
      this.controller?.abort();
      this.failed = "";
    }
    const seq = ++this.readSeq;
    const ctrl = (this.controller = new AbortController());
    this.reading = true;
    getJson<unknown>("/api/host/accounts", ctrl.signal)
      .then(
        (raw) => {
          if (seq !== this.readSeq || ctrl.signal.aborted) return;
          this.data = tidyHostAccounts(raw);
          this.failed = "";
          this.readAt = performance.now();
        },
        (err) => {
          if (seq !== this.readSeq || ctrl.signal.aborted) return;
          this.failed = err instanceof Error ? err.message : String(err);
        },
      )
      .finally(() => {
        if (seq === this.readSeq) {
          this.reading = false;
          if (this.controller === ctrl) this.controller = null;
        }
      });
  }

  async launchAccount(username: string, label: string): Promise<void> {
    const key = `user:${username.toLowerCase()}`;
    if (this.launching.has(key)) return;
    this.launching.add(key);
    this.notes.delete(key);
    try {
      const reply = tidyLaunchReply(
        await postHost("/api/host/accounts/launch", {
          username,
        }),
      );
      if (reply.failed.length > 0) {
        const errMsg = reply.failed[0].error;
        monitor.note(`Launch: ${errMsg}`, label, "err");
        this.sayRow(key, errMsg, true);
      } else if (reply.skipped.length > 0) {
        monitor.note("Launch: already running", label, "cmd");
        this.sayRow(key, "Already running.");
      } else {
        monitor.note("Launch: done", label, "cmd");
        this.sayRow(key, "Launched.");
      }
      this.keepAccounts(true);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`Launch: ${message}`, label, "err");
      this.sayRow(key, message, true);
    } finally {
      this.launching.delete(key);
    }
  }

  async launchGroup(groupName: string): Promise<void> {
    const group = this.savedGroups.find((g) => g.name === groupName);
    if (!group) return;
    const key = `group:${group.name.toLowerCase()}`;
    if (this.launching.has(key)) return;
    const offline = Math.max(0, group.totalCount - group.onlineCount);
    const count = offline || group.totalCount;
    const confirmed = await monitor.ask(
      `Launch group ${group.name}?`,
      `Launch ${plural(count, "account")} in ${group.name}.`,
      "Launch group",
    );
    if (!confirmed) return;

    if (this.launching.has(key)) return;
    this.launching.add(key);
    this.notes.delete(key);
    try {
      const reply = tidyLaunchReply(
        await postHost("/api/host/accounts/launch", {
          group: group.name,
        }),
      );
      const logParts: string[] = [];
      const rowFrags: TextFragment[] = [];
      const pushSep = () => {
        if (rowFrags.length > 0) rowFrags.push({ text: " · " });
      };
      if (reply.launched.length > 0) {
        const text = `Launched ${reply.launched.length}`;
        logParts.push(text);
        pushSep();
        rowFrags.push({ text });
      }
      if (reply.skipped.length > 0) {
        const text = `${reply.skipped.length} already online`;
        logParts.push(text);
        pushSep();
        rowFrags.push({ text });
      }
      if (reply.failed.length > 0) {
        logParts.push(`${plural(reply.failed.length, "account")} failed`);
        pushSep();
        rowFrags.push({ text: `${reply.failed.length} failed: ` });
        reply.failed.forEach((f, idx) => {
          if (idx > 0) rowFrags.push({ text: ", " });
          if (f.username) {
            rowFrags.push({ text: f.username, priv: true });
            rowFrags.push({ text: ` (${f.error})` });
          } else {
            rowFrags.push({ text: f.error });
          }
        });
      }
      const bad = reply.failed.length > 0 && reply.launched.length === 0;
      monitor.note(
        `Launch group ${group.name}: ${logParts.join(" · ") || "Done."}`,
        "",
        bad ? "err" : "cmd",
      );
      this.sayRow(
        key,
        rowFrags.length > 0 ? rowFrags : [{ text: "Done." }],
        bad,
      );
      this.keepAccounts(true);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`Launch group ${group.name}: ${message}`, "", "err");
      this.sayRow(key, message, true);
    } finally {
      this.launching.delete(key);
    }
  }
}

export const launchStore = new LaunchStore();
