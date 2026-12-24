// Reactive store for per-bot Script Options (inline Scripts tab) and the pre-start Script Options
// dialog (matching desktop & Android start flow).

import { SvelteMap } from "svelte/reactivity";
import { botPath, getJson } from "./api";
import { commands, usedDefaults } from "./commands.svelte";
import { can, nameOf, scriptRuns, START } from "./model";
import {
  botScriptKey,
  buildOptionsPayload,
  findOptionDecl,
  optionKey,
  parseWholeInt,
  scriptFileName,
  shouldConfigureOptions,
  tidyScriptOptions,
} from "./scriptOptions";
import { monitor } from "./state.svelte";
import type {
  BotEntry,
  ScriptOptionDecl,
  ScriptOptionsReply,
} from "./types";

export interface StartOptionsModalState {
  readonly botId: string;
  readonly label: string;
  readonly expectedScript: string | null;
  readonly initialScript: string | null;
  readonly stop: boolean;
  opts: ScriptOptionsReply;
  readonly edits: SvelteMap<string, unknown>;
  reset: boolean;
  sending: boolean;
  problem: string;
}

class ScriptOptionsStore {
  // Inline Scripts tab state ---------------------------------------------------------------------
  of = $state<{ readonly id: string; readonly script: string | null } | null>(
    null,
  );
  options = $state<ScriptOptionsReply | null>(null);
  problem = $state<string>("");
  edits = new SvelteMap<string, unknown>();
  replaceTick = $state<number>(0);

  private inFlight: {
    id: string;
    script: string | null;
    controller: AbortController;
  } | null = null;

  // Pre-start modal state ------------------------------------------------------------------------
  startModal = $state<StartOptionsModalState | null>(null);

  // Derived inline state -------------------------------------------------------------------------
  unsaved = $derived<boolean>(this.edits.size > 0);

  invalid = $derived.by<boolean>(() => {
    for (const [key, value] of this.edits) {
      if (
        findOptionDecl(this.options, key)?.kind === "int" &&
        parseWholeInt(value) == null
      ) {
        return true;
      }
    }
    return false;
  });

  modalInvalid = $derived.by<boolean>(() => {
    const modal = this.startModal;
    if (!modal) return false;
    return modal.opts.categories.some((cat) =>
      cat.options.some(
        (opt) =>
          opt.kind === "int" &&
          parseWholeInt(this.modalValue(cat.name, opt)) == null,
      ),
    );
  });

  unsavedFor(botId: string): boolean {
    return this.of?.id === botId && this.edits.size > 0;
  }

  private resetInline(): void {
    this.of = null;
    this.options = null;
    this.problem = "";
    this.edits.clear();
  }

  abortSync(): void {
    if (this.inFlight) {
      this.inFlight.controller.abort();
      this.inFlight = null;
    }
  }

  /** Called when another script is loaded or options are saved via pre-start dialog. */
  replaced(id: string): void {
    let touched = false;
    if (this.inFlight?.id === id) {
      this.inFlight.controller.abort();
      this.inFlight = null;
      touched = true;
    }
    if (this.of?.id === id) {
      this.resetInline();
      touched = true;
    }
    if (touched) {
      this.replaceTick += 1;
    }
  }

  /** Loads options for `bot` if they aren't already loaded for this bot & script. */
  sync(bot: BotEntry): void {
    const script = botScriptKey(bot);
    if (
      this.of?.id === bot.id &&
      (this.of.script === script || this.edits.size > 0)
    ) {
      return;
    }
    if (this.inFlight?.id === bot.id && this.inFlight.script === script) {
      return;
    }
    this.abortSync();
    if (this.of?.id !== bot.id) {
      this.resetInline();
    }
    const controller = new AbortController();
    const mine = { id: bot.id, script, controller };
    this.inFlight = mine;

    void getJson<ScriptOptionsReply>(
      botPath(bot.id, "/script/options"),
      controller.signal,
    ).then(
      (raw) => {
        if (this.inFlight !== mine || controller.signal.aborted) return;
        this.inFlight = null;
        this.of = { id: bot.id, script };
        this.options = tidyScriptOptions(raw);
        this.problem = "";
        this.edits.clear();
      },
      (err) => {
        if (this.inFlight !== mine || controller.signal.aborted) return;
        this.inFlight = null;
        this.of = { id: bot.id, script };
        this.options = null;
        this.problem = err instanceof Error ? err.message : String(err);
        this.edits.clear();
      },
    );
  }

  again(bot: BotEntry): void {
    this.abortSync();
    this.of = null;
    this.options = null;
    this.problem = "";
    this.sync(bot);
  }

  inlineValue(category: string, opt: ScriptOptionDecl): unknown {
    const key = optionKey(category, opt.name);
    return this.edits.has(key) ? this.edits.get(key) : opt.value;
  }

  edit(key: string, rawValue: unknown): void {
    const opt = findOptionDecl(this.options, key);
    if (!opt) return;
    const next =
      opt.kind === "int" ? (parseWholeInt(rawValue) ?? rawValue) : rawValue;
    if (next === opt.value) {
      this.edits.delete(key);
    } else {
      this.edits.set(key, next);
    }
  }

  discard(): void {
    this.edits.clear();
  }

  private async store(
    id: string,
    route: string,
    payload: unknown,
    done: string,
  ): Promise<void> {
    const reply = await commands.send(id, route, payload);
    if (!reply || this.of?.id !== id) return;
    this.options = tidyScriptOptions(reply);
    this.edits.clear();
    commands.say(id, done);
  }

  async save(): Promise<void> {
    if (!this.of || this.edits.size === 0 || this.invalid) return;
    await this.store(
      this.of.id,
      "/script/options",
      buildOptionsPayload(this.edits),
      "Script Options saved.",
    );
  }

  async toDefaults(): Promise<void> {
    const bot = this.of ? monitor.byId(this.of.id) : undefined;
    if (!bot) return;
    const ok = await monitor.ask(
      "Reset to defaults?",
      [
        {
          text: `Reset all Script Options for ${scriptFileName(this.options?.script)} on `,
        },
        { text: nameOf(bot), priv: true },
        { text: " back to defaults and save?" },
      ],
      "Reset",
      true,
    );
    if (!ok) return;
    await this.store(
      bot.id,
      "/script/options?reset=1",
      undefined,
      "Script Options reset to defaults.",
    );
  }

  // Pre-start Script Options dialog --------------------------------------------------------------
  modalValue(category: string, opt: ScriptOptionDecl): unknown {
    const modal = this.startModal;
    if (!modal) return opt.value;
    const key = optionKey(category, opt.name);
    if (modal.edits.has(key)) return modal.edits.get(key);
    return modal.reset ? opt.default : opt.value;
  }

  openStartOptions(
    bot: BotEntry,
    {
      preloaded,
      label = "",
      stop = false,
    }: {
      preloaded: ScriptOptionsReply;
      label?: string;
      stop?: boolean;
    },
  ): void {
    const tidied = tidyScriptOptions(preloaded);
    this.startModal = {
      botId: bot.id,
      label,
      expectedScript: tidied.script ?? botScriptKey(bot),
      initialScript: botScriptKey(bot),
      stop,
      opts: tidied,
      edits: new SvelteMap<string, unknown>(),
      reset: false,
      sending: false,
      problem: "",
    };
  }

  closeStartOptions(force = false): void {
    if (!force && this.startModal?.sending) return;
    this.startModal = null;
  }

  editStartOption(key: string, rawValue: unknown): void {
    const modal = this.startModal;
    if (!modal || modal.sending) return;
    const opt = findOptionDecl(modal.opts, key);
    if (!opt) return;
    const val =
      opt.kind === "int" ? (parseWholeInt(rawValue) ?? rawValue) : rawValue;
    const base = modal.reset ? opt.default : opt.value;
    if (val === base) {
      modal.edits.delete(key);
    } else {
      modal.edits.set(key, val);
    }
    modal.problem = "";
  }

  resetStartOptions(): void {
    const modal = this.startModal;
    if (!modal || modal.sending) return;
    modal.reset = true;
    modal.edits.clear();
    modal.problem = "";
  }

  async submitStartOptions(): Promise<void> {
    const mine = this.startModal;
    if (!mine || mine.sending || this.modalInvalid) return;
    const bot = monitor.byId(mine.botId);
    if (!bot) {
      this.closeStartOptions(true);
      return;
    }
    const currentScript = botScriptKey(bot);
    if (
      mine.expectedScript &&
      currentScript &&
      currentScript !== mine.expectedScript &&
      currentScript !== mine.initialScript
    ) {
      mine.problem =
        "Another script was loaded on this bot. Close this dialog and try again.";
      return;
    }

    mine.sending = true;
    mine.problem = "";
    const payload = buildOptionsPayload(mine.edits);
    const hasChanges =
      mine.edits.size > 0 || mine.reset || mine.opts.options !== "saved";
    const startRoute = mine.stop ? `${START.route}?stop=1` : START.route;

    try {
      let reply;
      if (can(bot, "scriptLoad", monitor.hostCapabilities)) {
        const body = hasChanges
          ? { ...(mine.reset ? { resetOptions: true } : {}), options: payload }
          : undefined;
        reply = await commands.send(bot.id, startRoute, body, true);
      } else {
        if (hasChanges) {
          const optRoute = mine.reset
            ? "/script/options?reset=1"
            : "/script/options";
          const saved = await commands.send(bot.id, optRoute, payload, true);
          if (!saved) {
            if (this.startModal === mine) {
              mine.sending = false;
              mine.problem =
                "Options are already being saved on this bot. Wait a moment and try again.";
            }
            return;
          }
          this.replaced(bot.id);
          mine.opts = tidyScriptOptions(saved);
          mine.edits.clear();
          mine.reset = false;
        }
        reply = await commands.send(bot.id, startRoute, undefined, true);
      }

      if (reply) {
        this.replaced(bot.id);
        if (this.startModal === mine) {
          this.closeStartOptions(true);
        }
        const name =
          mine.label ||
          scriptFileName(mine.opts.script) ||
          bot.snapshot?.script.name ||
          "Script";
        commands.say(bot.id, `Started ${name}.`);
      } else if (this.startModal === mine) {
        mine.sending = false;
        mine.problem =
          "Another start command is already in flight on this bot. Wait a moment and try again.";
      }
    } catch (err) {
      const message =
        err instanceof Error && err.message
          ? err.message
          : "Couldn't start script.";
      if (this.startModal === mine) {
        mine.sending = false;
        mine.problem = message;
      } else {
        monitor.toast(message, { name: nameOf(bot), bad: true });
      }
    }
  }

  /** Starts a single bot's loaded script, opening the Script Options dialog first when appropriate. */
  async startBot(
    bot: BotEntry,
    { stop = false }: { stop?: boolean } = {},
  ): Promise<void> {
    if (this.unsavedFor(bot.id)) {
      const ok = await monitor.ask(
        "Start without saving Script Options?",
        "Your Script Options changes in the Scripts tab haven't been saved yet. Discard them and continue?",
        "Discard & continue",
        true,
      );
      if (!ok) return;
      this.discard();
    }

    const startRoute = stop ? `${START.route}?stop=1` : START.route;
    let target = bot;

    if (can(bot, "scriptOptions", monitor.hostCapabilities)) {
      const release = commands.hold(bot.id, START.route);
      if (!release) return;
      const expectedScript = botScriptKey(bot);
      let opts: ScriptOptionsReply | null = null;
      try {
        opts = tidyScriptOptions(
          await getJson<ScriptOptionsReply>(botPath(bot.id, "/script/options")),
        );
      } catch {
        // Fall through to direct start.
      } finally {
        release();
      }

      const latest = monitor.byId(bot.id);
      if (
        !latest ||
        !latest.online ||
        scriptRuns(latest) ||
        latest.snapshot?.auto ||
        (expectedScript && botScriptKey(latest) !== expectedScript)
      ) {
        return;
      }
      if (shouldConfigureOptions(opts)) {
        if (
          typeof document !== "undefined" &&
          document.querySelector("dialog[open]")
        ) {
          return;
        }
        this.openStartOptions(latest, { preloaded: opts!, stop });
        return;
      }
      target = latest;
    }

    const reply = await commands.send(target.id, startRoute);
    if (reply && usedDefaults(reply)) {
      commands.say(
        target.id,
        "Started with default Script Options (none were saved).",
      );
    } else if (reply) {
      commands.say(
        target.id,
        `Started ${target.snapshot?.script.name || "script"}.`,
      );
    }
  }
}

export const scriptOptions = new ScriptOptionsStore();
