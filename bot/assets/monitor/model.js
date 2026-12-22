// What the state means: how a bot is, what needs the user, and what can be done about it.

import { app } from "./api.js";
import { esc, span, store, who } from "./ui.js";

/** A tab whose game hasn't answered for this long isn't responding. */
const STALE_MS = 15000;
/** What a Turu that doesn't say what it can do (before 2026-12) lets a monitor do: hub.rs's `FEATURES_BEFORE`, which a test there compares. */
const BEFORE = ["script", "scriptOptions", "move", "auto", "log"];

export const bots = () => app.state?.bots ?? [];
export const byId = id => bots().find(b => b.id === id);
export const nameOf = b => b.snapshot?.name || b.label;
/** A map's name without its room: "battleon-1234" is battleon. */
export const roomless = map => String(map ?? "").replace(/-.*$/, "");
export const machineOf = b => b.machine ?? "This PC";
export const perHour = (n, seconds) => seconds >= 60 ? Math.round(n * 3600 / seconds) : null;
export const goldPerHour = b => { const s = b.online && b.snapshot?.session; return s ? perHour(s.gold, s.seconds) : null; };
export const inGame = b => b.online && ["playing", "dead", "loading"].includes(b.snapshot?.state);
export const paused = b => b.snapshot?.script.status === "[Paused]";
export const scriptRuns = b => !!(b.online && b.snapshot?.script.running);

/** Where it runs, as markup: its tab, Army client (whose label is an account's), or a past run. */
export const placeOf = b => b.kind === "offline" ? "Last run" : b.id.includes("army:") ? (b.label === nameOf(b) ? "Army" : `Army · <span class="priv">${esc(b.label)}</span>`) : esc(b.label);

export const answersLate = b => b.online && b.kind === "tab" && b.snapshot && app.link === "live"
  // While nobody watched, the bots were read twice a minute: give the first reading time to come.
  && performance.now() - app.since > STALE_MS && app.state.now - b.snapshot.sampledAt > STALE_MS;

// No gains ("stalledSince") can be muted for a character whose scripts wait on purpose.
const MUTED = "turu-monitor-no-gains-off";
const muted = new Set(store.list(MUTED));
const muteKey = b => nameOf(b).toLowerCase();
export const isMuted = b => muted.has(muteKey(b));
export function mute(b, on) {
  on ? muted.add(muteKey(b)) : muted.delete(muteKey(b));
  store.set(MUTED, muted.size ? JSON.stringify([...muted]) : null);
}
export const stalledFor = b => b.online && b.stalledSince != null ? app.state.now - b.stalledSince : null;

const STATES = {
  playing: ["Idle", "ok"], dead: ["Dead", "bad"], loading: ["Loading", "warn"],
  loggedOut: ["Logged out", "off"], notLoaded: ["Game not loaded", "off"],
};
/** [what it's doing, "ok" | "warn" | "bad" | "off"]. */
export function status(b) {
  const s = b.snapshot;
  if (!b.online) return ["Offline", "off"];
  if (!s) return [b.kind === "army" ? "Starting" : "Waiting", "off"];
  if (answersLate(b)) return ["Not responding", "bad"];
  if (s.relogging) return ["Relogging", "warn"];
  if (s.script.status === "[Error]") return ["Script error", "bad"];
  if (s.state === "playing") {
    if (s.script.running) {
      if (paused(b)) return ["Paused", "warn"];
      const quiet = stalledFor(b);
      return quiet != null && !isMuted(b) ? [`No gains ${span(quiet)}`, "warn"] : ["Running", "ok"];
    }
    if (s.auto) return [s.auto, "ok"];
    if (s.manualHold) return ["Manual hold", "warn"];
  }
  return STATES[s.state] ?? [String(s.state), "off"];
}

/**
 * What needs the user about a bot, or null: how bad, why, and the one thing that fixes it (a
 * command, or a section to open).
 */
export function trouble(b) {
  if (!b.online || !b.snapshot) return null;
  const s = b.snapshot, script = s.script.name ?? "The script";
  if (answersLate(b)) return { kind: "bad", why: `No response for ${span(app.state.now - s.sampledAt)}. The game may be frozen.` };
  if (s.script.status === "[Error]") {
    return { kind: "bad", why: `${script} stopped with an error.`, open: "log", command: s.state === "playing" && s.script.name ? { ...START, label: "Restart" } : null };
  }
  if (s.state === "loggedOut" && !s.relogging) return { kind: "bad", why: "Logged out. Auto Relogin isn't reconnecting it.", command: LOGIN };
  if (status(b)[0].startsWith("No gains")) return { kind: "warn", why: `${script} is running, but hasn't gained anything for ${span(stalledFor(b))}.`, open: "log" };
  return null;
}

// What can be done. A command: label, route, icon, look ("pri", "dan" or none), and its question (markup).

export const START = { label: "Start", route: "/script/start", icon: "play", look: "pri" };
/** Opens Search Scripts: what it loads is chosen there. */
export const LOAD = { label: "Load script", route: "/script/load", icon: "scripts", look: "" };
export const RESUME = { label: "Resume", route: "/script/resume", icon: "play", look: "" };
export const PAUSE = { label: "Pause", route: "/script/pause", icon: "pause", look: "" };
export const STOP = { label: "Stop", route: "/script/stop", icon: "stop", look: "dan", ask: b => `Stop ${esc(b.snapshot?.script.name ?? "the script")} on ${who(nameOf(b))}?` };
export const AUTO = { label: "Auto Attack", route: "/auto/attack", icon: "sword", look: "" };
export const HUNT = { label: "Auto Hunt", route: "/auto/hunt", icon: "sword", look: "" };
export const AUTO_STOP = { label: "Stop auto", route: "/auto/stop", icon: "stop", look: "dan" };
export const HOUSE = { label: "House", route: "/map/house", icon: "house", look: "" };
export const RELOGIN = { label: "Relogin", route: "/relogin", icon: "relog", look: "", ask: b => `Relog ${who(nameOf(b))}? This logs the account out and back in.` };
export const LOGOUT = { label: "Log out", route: "/logout", icon: "logout", look: "dan", ask: b => `Log out ${who(nameOf(b))}? Auto Relogin won't reconnect it.` };
export const LOGIN = { label: "Log in", route: "/login", icon: "login", look: "pri" };
export const FORGET = { label: "Forget", route: "/forget", icon: "trash", look: "dan", ask: b => `Remove ${who(nameOf(b))} from this list? Its saved events and history will also be cleared.` };
export const FOCUS = { label: "Show on PC", route: "/focus", icon: "focus", look: "" };
export const RESTART = { label: "Restart client", route: "/restart", icon: "relog", look: "", ask: b => `Restart ${who(nameOf(b))}? The client will close and relaunch.` };
export const CLOSE = { label: "Close", route: "/close", icon: "x", look: "dan", ask: b => `Close ${who(nameOf(b))}?` };
export const MANUAL_HOLD = { label: "Manual hold", route: "/manual/hold", icon: "pause", look: "" };
export const MANUAL_RELEASE = { label: "Release hold", route: "/manual/release", icon: "play", look: "pri" };

/** Those a selection has besides. Two that share a route differ in `id`; `asks` names the dialog that fills them in. */
export const JOIN = { label: "Join map", route: "/map/join", icon: "pin", look: "", asks: "join" };
export const GOTO = { label: "Go to player", route: "/player/goto", icon: "person", look: "", asks: "goto" };
/** Puts one loadout on several bots: the dialog asks which. */
export const EQUIP_SET = { label: "Equip loadout", route: "/loadout/equip", icon: "vault", look: "", asks: "loadout" };
const option = (label, name, value, icon) => ({ id: `${name} ${value}`, label, route: "/game/options", payload: { [name]: value }, icon, look: "" });
export const HEADLESS = [option("Headless Mode on", "headlessMode", true, "eyeoff"), option("Headless Mode off", "headlessMode", false, "eye")];
export const LAG_KILLER = [option("Lag Killer on", "lagKiller", true, "eyeoff"), option("Lag Killer off", "lagKiller", false, "eye")];

/** Which bots a command applies to now. */
export const applies = {
  [START.route]: b => b.online && !!b.snapshot?.script.name && !b.snapshot.script.running && !b.snapshot.auto,
  [LOAD.route]: b => b.online && !!b.snapshot && can(b, "scriptLoad"),
  [STOP.route]: scriptRuns,
  [AUTO.route]: b => b.online && b.snapshot?.state === "playing" && !b.snapshot.script.running && !b.snapshot.auto,
  [AUTO_STOP.route]: b => b.online && !!b.snapshot?.auto,
  [RELOGIN.route]: inGame,
  [JOIN.route]: b => inGame(b) && can(b, "move"),
  [GOTO.route]: b => inGame(b) && can(b, "goto"),
  [EQUIP_SET.route]: b => inGame(b) && can(b, "vault"),
  "/game/options": b => b.online && !!b.snapshot && can(b, "gameOptions"),
  [FORGET.route]: b => !b.online && b.kind !== "tab",
};

/** The buttons of a bot's run line. */
export function runCommands(b) {
  if (!b.online) return applies[FORGET.route](b) ? [FORGET] : [];
  if (scriptRuns(b)) return [paused(b) ? RESUME : PAUSE, STOP];
  if (b.snapshot?.auto) return [{ ...AUTO_STOP, label: `Stop ${b.snapshot.auto}` }];
  if (b.snapshot?.state === "loggedOut") return [LOGIN];
  return b.snapshot?.script.name ? [START] : [];
}

/** Whether a bot's machine has what a section or button needs (bot/src/monitor/hub.rs, `FEATURES`). */
export const can = (b, feature) => (b.machine ? b.capabilities?.features ?? BEFORE : app.state.capabilities?.features ?? BEFORE).includes(feature);

/** Why a bot takes no commands from this page, or null when it does. */
export function readOnly(b) {
  if (!app.state.allowControl) return "Read-only mode. Turn on Allow Control in Turu (Options › Application › Monitor & Control) to send commands.";
  if (b.online && b.capabilities && !b.capabilities.commands) return `${b.machine} is read-only. Turn on Accept Commands on that machine (Options › Application › Report to Another Monitor) to send commands.`;
  return null;
}

/** An event's mark on a chart and in a list. */
export const EVENT_KIND = { drop: "ok", death: "bad", scriptError: "bad", connectionLost: "bad", relogin: "warn", logout: "warn", scriptOptions: "warn" };
