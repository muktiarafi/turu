// Command execution: per-bot commands with inline/toast answers, 3 s slow-remote indicator,
// and bulk multi-bot jobs with live progress and retry.

import { tick } from "svelte";
import { SvelteMap } from "svelte/reactivity";
import { postBot } from "./api";
import { plural } from "./format";
import { nameOf, type CommandDef, type TextFragment } from "./model";
import { router } from "./router.svelte";
import { monitor } from "./state.svelte";
import type { BotEntry, CommandReply } from "./types";

/** Commands running longer than this show "Waiting for <machine>". */
export const SLOW_MS = 3000;

export interface BotAnswer {
  readonly text: string;
  readonly bad: boolean;
  readonly until: number;
}

export interface BulkJobItem {
  readonly id: string;
  readonly name: string;
  readonly route: string;
  readonly payload?: unknown;
  readonly missed?: (reply: CommandReply) => string;
  state: "wait" | "ok" | "bad";
  why: string;
}

export interface BulkJob {
  readonly command: CommandDef;
  items: BulkJobItem[];
}

const routePath = (route: string): string => route.split("?")[0];

export const usedDefaults = (reply: CommandReply | null | undefined): boolean =>
  reply?.options === "defaults" && reply.optionsWindow === false;

function openBotId(): string | null {
  return router.place.page === "bot" ? router.place.id : null;
}

class CommandsStore {
  private pending = new SvelteMap<string, number>();
  private said = new SvelteMap<string, BotAnswer>();
  job = $state<BulkJob | null>(null);

  sentAt(id: string, route: string, as = routePath(route)): number | undefined {
    return this.pending.get(`${id} ${as}`);
  }

  /** Marks a route busy while preparing (e.g. checking Script Options before Start). */
  hold(id: string, route: string, as = routePath(route)): (() => void) | null {
    const key = `${id} ${as}`;
    if (this.pending.has(key)) return null;
    this.pending.set(key, performance.now());
    return () => {
      this.pending.delete(key);
    };
  }

  answerOf(id: string): BotAnswer | null {
    const entry = this.said.get(id);
    if (!entry) return null;
    if (monitor.nowPerf > entry.until) {
      return null;
    }
    return entry;
  }

  say(id: string, text: string, bad = false): void {
    const bot = monitor.byId(id);
    if (openBotId() === id) {
      this.said.set(id, {
        text,
        bad,
        until: performance.now() + (bad ? 15_000 : 5_000),
      });
    } else {
      monitor.toast(text, { name: bot ? nameOf(bot) : "", bad });
    }
  }

  async send(
    id: string,
    route: string,
    payload?: unknown,
    throws = false,
    as = routePath(route),
  ): Promise<CommandReply | null> {
    const bot = monitor.byId(id);
    const name = bot ? nameOf(bot) : id;
    const key = `${id} ${as}`;
    if (this.pending.has(key)) return null;
    this.pending.set(key, performance.now());
    this.said.delete(id);
    try {
      const reply = await postBot(id, route, payload);
      monitor.note(`POST ${route} done`, name, "cmd");
      return reply;
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      monitor.note(`POST ${route} failed: ${message}`, name, "err");
      if (throws) throw err;
      this.say(id, message, true);
      return null;
    } finally {
      this.pending.delete(key);
    }
  }

  async run(
    bot: BotEntry,
    command: CommandDef,
    done = "",
  ): Promise<CommandReply | null> {
    if (command.ask) {
      const confirmed = await monitor.ask(
        `${command.label}?`,
        command.ask(bot),
        command.label,
        command.look === "dan",
      );
      if (!confirmed) return null;
    }
    const reply = await this.send(bot.id, command.route, command.payload);
    if (reply && usedDefaults(reply)) {
      this.say(
        bot.id,
        "Started with default Script Options (none were saved).",
      );
    } else if (reply && done) {
      this.say(bot.id, done);
    } else if (
      reply &&
      openBotId() !== bot.id &&
      command.route !== "/forget"
    ) {
      monitor.toast(`${command.label}: done.`, { name: nameOf(bot) });
    }
    return reply;
  }

  clearJob(): void {
    this.job = null;
  }

  private async executeJobItems(items: BulkJobItem[]): Promise<void> {
    for (const item of items) {
      item.state = "wait";
      item.why = "";
    }
    await Promise.all(
      items.map(async (item) => {
        try {
          const reply = await postBot(item.id, item.route, item.payload);
          const missed = item.missed?.(reply) ?? "";
          item.state = missed ? "bad" : "ok";
          item.why =
            missed ||
            (usedDefaults(reply)
              ? "used default Script Options (none saved)"
              : "");
          monitor.note(
            `POST ${item.route} ${missed ? `answered: ${missed}` : "done"}`,
            item.name,
            missed ? "err" : "cmd",
          );
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          item.state = "bad";
          item.why = message;
          monitor.note(`POST ${item.route} failed: ${message}`, item.name, "err");
        }
      }),
    );
  }

  async runMany(list: readonly BotEntry[], command: CommandDef): Promise<void> {
    const able = list.filter((b) => !monitor.readOnlyOf(b));
    if (able.length === 0) return;
    const title = `${command.label}: ${plural(able.length, "bot")}?`;
    const fragments: TextFragment[] = [];
    able.forEach((b, idx) => {
      if (idx > 0) fragments.push({ text: ", " });
      fragments.push({ text: nameOf(b), priv: true });
    });
    const confirmed = await monitor.ask(
      title,
      fragments,
      command.label,
      command.look === "dan",
    );
    if (!confirmed) return;
    await this.each(
      command,
      able.map((b) => ({
        id: b.id,
        route: command.route,
        payload: command.payload,
      })),
    );
  }

  async each(
    command: CommandDef,
    items: readonly {
      readonly id: string;
      readonly route: string;
      readonly payload?: unknown;
      readonly missed?: (reply: CommandReply) => string;
    }[],
  ): Promise<void> {
    const focusWasInBulk =
      typeof document !== "undefined" &&
      Boolean(document.activeElement?.closest("#bulk"));
    const jobItems: BulkJobItem[] = items.map((item) => {
      const bot = monitor.byId(item.id);
      return {
        ...item,
        name: bot ? nameOf(bot) : item.id,
        state: "wait",
        why: "",
      };
    });
    this.job = { command, items: jobItems };
    if (focusWasInBulk) {
      void tick().then(() => {
        document
          .querySelector<HTMLButtonElement>('#bulk [data-do="clear-job"]')
          ?.focus();
      });
    }
    await this.executeJobItems(this.job.items);
  }

  async retry(): Promise<void> {
    if (!this.job) return;
    const failed = this.job.items.filter((i) => i.state === "bad");
    if (failed.length === 0) return;
    await this.executeJobItems(failed);
  }
}

export const commands = new CommandsStore();
