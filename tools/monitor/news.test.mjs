// What the web monitor notifies of, without a page: node --test tools/monitor/news.test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { compose, listed, setPref, support, tidyPrefs, wanted, watcher } from "../../bot/assets/monitor/news.js";

const T = 1_700_000_000_000;
const event = (seq, at, kind, text = kind) => ({ seq, at, kind, text });
const bot = (recent, more = {}) => ({ id: "a", online: true, stalledSince: null, lastSeen: T, recent, snapshot: { name: "Questwalker", sampledAt: T }, ...more });
const state = (now, ...bots) => ({ now, bots });
const kinds = news => news.flatMap(n => n.items.map(i => i.event));

test("what was there when the page opened is no news, and nothing is twice", () => {
  const w = watcher(), old = event(3, T, "death"), next = event(4, T + 5000, "scriptError", "Farm failed: no map");
  assert.deepEqual(w.scan(state(T, bot([old])), 0), []);
  assert.deepEqual(kinds(w.scan(state(T + 5000, bot([next, old])), 5000)), ["scriptError"]);
  // The connection came back with the same state, or the bot's events were looked at again.
  assert.deepEqual(w.scan(state(T + 9000, bot([next, old])), 9000), []);
});

test("several events come oldest first, and the kinds that are no news are left out", () => {
  const w = watcher();
  w.scan(state(T, bot([])), 0);
  const recent = [event(2, T + 3, "drop", "Void Aura x1"), event(1, T + 2, "login"), event(0, T + 1, "death")];
  assert.deepEqual(kinds(w.scan(state(T + 5, bot(recent)), 5)), ["death", "drop"]);
});

test("numbers that start over with the bot's Turu are still new", () => {
  const w = watcher();
  w.scan(state(T, bot([event(50, T, "death")])), 0);
  assert.deepEqual(kinds(w.scan(state(T + 9000, bot([event(0, T + 8000, "death")])), 9000)), ["death"]);
});

test("a clock set back, or numbers out of order, repeat nothing", () => {
  const w = watcher(), death = event(10, T + 1000, "death");
  w.scan(state(T, bot([event(9, T, "login")])), 0);
  assert.deepEqual(kinds(w.scan(state(T + 1000, bot([death])), 1000)), ["death"]);
  const back = bot([event(11, T + 950, "logout"), death]);
  assert.deepEqual(kinds(w.scan(state(T + 1000, back), 2000)), ["logout"]);
  assert.deepEqual(w.scan(state(T + 2000, back), 3000), []);
  assert.deepEqual(w.scan(state(T + 3000, back), 4000), []);
  const odd = bot([event(1, T, "login"), event(12, T + 5000, "death")]);
  w.scan(state(T + 5000, odd), 5000);
  assert.deepEqual(w.scan(state(T + 6000, odd), 6000), []);
});

test("a bot that comes later tells only what just happened", () => {
  const w = watcher();
  w.scan(state(T), 0);
  const late = bot([event(1, T + 99_000, "death"), event(0, T, "scriptError")]);
  assert.deepEqual(kinds(w.scan(state(T + 100_000, late), 100_000)), ["death"]);
});

test("a stall, a bot that went and a frozen game are told once each, and never for what was so already", () => {
  const w = watcher(), stalled = { stalledSince: T - 1 };
  assert.deepEqual(w.scan(state(T, bot([], stalled)), 0), []);
  assert.deepEqual(w.scan(state(T + 1, bot([], stalled)), 1), []);
  assert.deepEqual(kinds(w.scan(state(T + 2, bot([], { stalledSince: T + 2 })), 2)), ["gains"]);
  assert.deepEqual(w.scan(state(T + 3, bot([], { stalledSince: T + 2 })), 3), []);
  assert.deepEqual(kinds(w.scan(state(T + 4, bot([])), 4, { late: () => true })), ["connection"]);
  assert.deepEqual(w.scan(state(T + 5, bot([])), 5, { late: () => true }), []);
  const gone = bot([], { online: false, lastSeen: T + 200_000 });
  assert.deepEqual(kinds(w.scan(state(T + 200_000, gone), 200_000)), ["connection"]);
  assert.deepEqual(w.scan(state(T + 200_001, gone), 200_001), []);
});

test("a game already frozen when the page opens isn't told, and one that freezes is", () => {
  const w = watcher(), frozen = bot([]), later = { ...bot([]), snapshot: { name: "Questwalker", sampledAt: T + 70_000 } };
  assert.deepEqual(w.scan(state(T + 60_000, frozen), 0), []);
  assert.deepEqual(w.scan(state(T + 76_000, frozen), 16_000, { late: () => true }), []);
  w.scan(state(T + 80_000, later), 20_000);
  assert.deepEqual(kinds(w.scan(state(T + 100_000, later), 40_000, { late: () => true })), ["connection"]);
});

test("one lost connection is told once, with what follows it", () => {
  const w = watcher();
  w.scan(state(T, bot([])), 0);
  const recent = [event(1, T + 4000, "relogin"), event(0, T + 1000, "connectionLost")];
  assert.deepEqual(kinds(w.scan(state(T + 5000, bot(recent)), 5000)), ["connectionLost"]);
});

test("machine trouble is told when it starts, not when the page opens", () => {
  const w = watcher(), machines = [{ host: "vps-1", who: "vps-1", about: "memory", why: "Almost out of memory" }], s = state(T);
  assert.deepEqual(w.scan(s, 0, { machines }), []);
  assert.deepEqual(w.scan(s, 30_000, { machines }), []);
  const cpu = { ...machines[0], about: "cpu" };
  assert.deepEqual(kinds(w.scan(s, 31_000, { machines: [...machines, cpu] })), ["cpu"]);
  const tags = ["a", "b"].map(id => compose(null, w.scan(s, 31_500, { machines: [...machines, cpu, { ...cpu, id }] })[0].items, false).tag);
  assert.notEqual(tags[0], tags[1]);
  // Gone for a moment is the same trouble.
  w.scan(s, 32_000, { machines });
  assert.deepEqual(w.scan(s, 60_000, { machines: [...machines, cpu] }), []);
  // So is one that went on while the page wasn't connected.
  const asleep = 60_000 + 15 * 60_000;
  assert.deepEqual(w.scan(s, asleep, { machines: [...machines, cpu] }), []);
  // A tab in the background looks once a minute: what's gone stays gone.
  for (let at = asleep; at < asleep + 11 * 60_000; at += 60_000) w.scan(s, at, { machines });
  assert.deepEqual(kinds(w.scan(s, asleep + 11 * 60_000, { machines: [cpu] })), ["cpu"]);
});

test("a muted bot tells nothing, and its own choices come back after", () => {
  const prefs = tidyPrefs({ on: true }), error = { kind: "script", text: "x" }, death = { kind: "death", text: "Died" };
  assert.ok(wanted(prefs, "Questwalker", error) && !wanted(prefs, "Questwalker", death));
  setPref(prefs, "Questwalker", { own: { ...prefs.tell, death: true, script: false } });
  assert.ok(wanted(prefs, "QUESTWALKER", death) && !wanted(prefs, "Questwalker", error));
  setPref(prefs, "Questwalker", { muted: true });
  assert.ok(!wanted(prefs, "Questwalker", death) && wanted(prefs, "Miravane", error));
  setPref(prefs, "Questwalker", { muted: false });
  assert.ok(wanted(prefs, "Questwalker", death));
  setPref(prefs, "Questwalker", { own: null });
  assert.deepEqual(Object.keys(prefs.bots), []);
});

test("drops are by the list, as a part of the item's name", () => {
  const prefs = tidyPrefs({ tell: { drops: "list" }, items: "void aura, ,Larva" }), drop = text => wanted(prefs, "Questwalker", { kind: "drops", text });
  assert.ok(drop("Void Aura x3") && drop("Nulgath Larvae x1") && !drop("Gem of Nulgath x1"));
  assert.ok(!listed("", "Void Aura") && !listed(" , ", "Void Aura"));
});

test("what was saved may be anything", () => {
  for (const saved of [null, 3, [], { tell: 1, bots: [], items: 4 }, { bots: { b: 1, a: { own: { drops: "x", death: 1 } } } }]) {
    const prefs = tidyPrefs(saved);
    assert.equal(prefs.on, false);
    assert.equal(wanted(prefs, "constructor", { kind: "script", text: "" }), true);
    setPref(prefs, "__proto__", { muted: true });
    assert.equal(wanted(tidyPrefs(JSON.parse(JSON.stringify(prefs))), "__proto__", { kind: "script", text: "" }), false);
  }
});

test("in streamer mode no name is in it, and the same news has the same tag", () => {
  const items = [{ kind: "script", event: "scriptError", text: "Farm failed: Questwalker isn't in Moonfarer's room", at: T, seq: 4 }];
  const open = compose("Questwalker", items, false), hidden = compose("Questwalker", items, true);
  assert.deepEqual([open.title, open.body], ["Questwalker", items[0].text]);
  assert.deepEqual([hidden.title, hidden.body], ["One of your bots", "Its script failed"]);
  assert.equal(open.tag, hidden.tag);
  const many = compose("Questwalker", Array.from({ length: 5 }, (_, i) => ({ kind: "drops", event: "drop", text: `Gem x${i}`, at: T, seq: i })), false);
  assert.deepEqual(many.body.split("\n"), ["Dropped Gem x0", "Dropped Gem x1", "Dropped Gem x2", "and 2 more"]);
});

test("the panel says why a device can't", () => {
  const fine = { secure: true, api: true, permission: "default", apple: false, standalone: false, port: "9121" };
  assert.ok(support(fine).can);
  assert.match(support({ ...fine, secure: false }).command, /^tailscale serve --bg 9121$/);
  assert.match(support({ ...fine, api: false, apple: true }).why, /Home Screen/);
  assert.match(support({ ...fine, permission: "denied" }).why, /blocks them/);
});
