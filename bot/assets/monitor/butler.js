// Butler: the online Butler accounts on a bot's machine, whom they follow, and Summon, Release,
// Summon all, Release all, Follow and Stop following.

import { app, botPath, get, note, post } from "./api.js";
import { mapHtml } from "./fleet.js";
import { bots, byId, can, inGame, nameOf, readOnly } from "./model.js";
import { esc, icon, plural, who } from "./ui.js";

const POLL_MS = 3000;

let masterId = null;
let data = null;
let dataFor = null;
let req = 0;
let readingFor = null;
let readingReq = 0;
let failed = "";
let sending = "";
let followTarget = "";
let said = null;
let timer = null;
let open = false;
let changed = () => {};

export const wire = f => { changed = f; };
export const setFollowTarget = value => { followTarget = value; };

/** Online bots whose Turu supports Butler, preferring logged-in tabs first. */
const butlerBots = () => bots()
  .filter(b => b.online && can(b, "butler"))
  .sort((a, b) => Number(inGame(b)) - Number(inGame(a)) || Number(b.id.includes("tab:")) - Number(a.id.includes("tab:")));

function chosenMaster() {
  const list = butlerBots();
  if (!list.length) return null;
  if (masterId && list.some(b => b.id === masterId)) return byId(masterId);
  if (masterId !== list[0].id) {
    req++;
    masterId = list[0].id;
    data = null;
    dataFor = null;
    readingFor = null;
    readingReq = 0;
    failed = "";
    said = null;
  }
  return list[0];
}

export function selectMaster(id) {
  if (masterId === id) return;
  req++;
  masterId = id;
  data = null;
  dataFor = null;
  readingFor = null;
  readingReq = 0;
  failed = "";
  said = null;
  readButler(true);
  changed();
}

function say(html, bad = false) {
  said = { html, bad, until: performance.now() + (bad ? 15000 : 6000) };
  changed();
}
function saidHtml() {
  if (!said) return "";
  if (performance.now() > said.until) { said = null; return ""; }
  return `<p class="said${said.bad ? " bad" : ""}" role="status">${said.html}</p>`;
}

export function syncButler(active) {
  const entered = active && !open;
  open = active;
  if (!active) {
    req++;
    clearInterval(timer);
    timer = null;
    readingFor = null;
    readingReq = 0;
    return;
  }
  const m = chosenMaster();
  if (!m) {
    req++;
    clearInterval(timer);
    timer = null;
    masterId = null;
    data = null;
    dataFor = null;
    readingFor = null;
    readingReq = 0;
    failed = "";
    said = null;
    return;
  }
  if (entered) {
    failed = "";
    readButler(true);
  } else if ((!data || dataFor !== m.id) && !(readingFor === m.id && readingReq === req) && !failed) {
    readButler();
  }
  if (!timer) {
    timer = setInterval(() => {
      const cur = chosenMaster();
      if (open && cur && !sending && !(readingFor === cur.id && readingReq === req) && !failed) readButler();
    }, POLL_MS);
  }
}

export function readButler(force = false) {
  const m = chosenMaster();
  if (!m) return;
  const id = m.id;
  if (!force && readingFor === id && readingReq === req) return;
  const mine = ++req;
  readingFor = id;
  readingReq = mine;
  failed = "";
  get(botPath(id, "/butler")).then(
    reply => { if (mine === req && masterId === id) { data = reply; dataFor = id; failed = ""; } },
    e => { if (mine === req && masterId === id) failed = e.message; },
  ).finally(() => {
    if (readingReq === mine) { readingFor = null; readingReq = 0; }
    if (mine === req) changed();
  });
}

export async function butlerAction(key, route, label = "") {
  const m = chosenMaster();
  if (!m || sending) return false;
  const id = m.id;
  const kind = key.split(":")[0];
  req++;
  sending = key;
  said = null;
  changed();
  try {
    const reply = await post(id, route);
    req++;
    if (masterId === id) {
      data = reply;
      dataFor = id;
      failed = "";
      if (label) say(label);
      else if (kind === "summon-all") say("Summoned available accounts.");
      else if (kind === "release-all") say("Released all followers.");
      else if (kind === "unfollow") say("Stopped following.");
    }
    note(`Butler ${kind}: done`, nameOf(m));
    return true;
  } catch (e) {
    note(`Butler ${kind}: failed`, nameOf(m), "err");
    if (masterId === id) say(esc(e.message), true);
    return false;
  } finally {
    sending = "";
    changed();
  }
}

export async function submitFollow() {
  const target = followTarget.trim();
  if (!target) return;
  const ok = await butlerAction(
    "follow-form",
    `/butler/follow?master=${encodeURIComponent(target)}`,
    `Following ${who(target)}.`,
  );
  if (ok) {
    followTarget = "";
    changed();
  }
}

const dot = (kind, html) => `<span class="state ${kind}"><i class="dot"></i><span>${html}</span></span>`;

export function butlerPage() {
  if (!app.state) return `<div class="sheet waiting" role="status" aria-label="Loading Butler">${"<div class=\"row\"><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  const list = butlerBots();
  const master = chosenMaster();
  if (!master) {
    const anyOnline = bots().some(b => b.online);
    return `<section class="sheet empty"><h2>${anyOnline ? "No online bot supports Butler" : "No bots are online"}</h2><p>${anyOnline ? "Update Turu on those machines to summon or follow accounts from here." : "Open a game tab in Turu or launch an account first, then summon or follow accounts here."}</p></section>`;
  }
  if (!data || dataFor !== master.id) {
    if (failed) return `<section class="sheet empty"><h2>Couldn't read Butler</h2><p>${esc(failed)}</p><button type="button" class="btn" data-butler="again">Try again</button></section>`;
    return `<div class="sheet waiting" role="status" aria-label="Reading Butler">${"<div class=\"row\"><i></i><i></i><i></i></div>".repeat(4)}</div>`;
  }

  const why = readOnly(master);
  const allow = !why && !!data.enabled;
  const accounts = data.accounts ?? [];
  const summonable = accounts.filter(a => !a.summoned && !a.unavailable).length;
  const followers = data.followers ?? [];
  const masterSelect = list.length > 1
    ? `<label class="inline-select"><span>Acting as</span><select class="priv" data-butler-master>${list.map(b => `<option value="${esc(b.id)}"${b.id === master.id ? " selected" : ""}>${esc(nameOf(b))}</option>`).join("")}</select></label>`
    : `<span class="butler-who">Acting as ${who(data.username || nameOf(master))}</span>`;

  const followingBanner = data.following
    ? `<div class="butler-banner">
        <p>${dot("warn", "Following")} ${who(data.following.master)}${data.following.summoned ? " (summoned)" : ""}${data.following.parked ? " · parked" : ""}</p>
        ${allow ? `<button type="button" class="btn dan" data-butler-cmd="unfollow" data-butler-route="/butler/unfollow" data-butler-msg="Stopped following."${sending === "unfollow" ? ' aria-busy="true"' : ""}>${icon("x")}<span>Stop following</span></button>` : ""}
      </div>`
    : "";

  const masterActs = allow && !data.following ? `<div class="acts">
    <button type="button" class="btn pri" data-butler-cmd="summon-all" data-butler-route="/butler/summon-all" data-butler-msg="Summoned available accounts."${!summonable || sending ? " disabled" : ""}${sending === "summon-all" ? ' aria-busy="true"' : ""}>${icon("butler")}<span>Summon all${summonable ? ` (${summonable})` : ""}</span></button>
    <button type="button" class="btn dan" data-butler-cmd="release-all" data-butler-route="/butler/release-all" data-butler-msg="Released all followers."${!followers.length || sending ? " disabled" : ""}${sending === "release-all" ? ' aria-busy="true"' : ""}>${icon("x")}<span>Release all${followers.length ? ` (${followers.length})` : ""}</span></button>
  </div>` : "";

  const followForm = allow && !data.following ? `<form id="butlerFollow" class="fields butler-follow">
    <label>Follow another account<input type="text" data-butler-target class="priv" placeholder="Master username" value="${esc(followTarget)}" maxlength="64" autocomplete="off" autocapitalize="none" spellcheck="false"></label>
    <button type="submit" class="btn"${sending === "follow-form" ? ' aria-busy="true"' : ""}>${icon("person")}<span>Follow</span></button>
  </form>` : "";

  const rows = accounts.map(a => {
    const key = a.username.toLowerCase();
    const where = [a.server && esc(a.server), a.map && mapHtml(a.map), a.cell && esc(a.cell)].filter(Boolean).join(" · ");
    const state = a.summoned ? dot("ok", "Summoned")
      : a.following ? dot("warn", `Following <span class="priv">${esc(a.following)}</span>`)
      : a.parking ? dot("warn", "Parking")
      : a.script ? dot("ok", esc(a.script))
      : dot("ok", "Online");
    const acts = !allow ? (a.unavailable ? `<span class="quiet">${esc(a.unavailable)}</span>` : "")
      : a.summoned
        ? `<button type="button" class="btn dan" data-butler-cmd="rel:${esc(key)}" data-butler-route="/butler/release?user=${encodeURIComponent(a.username)}" data-butler-msg="Released" data-butler-user="${esc(a.username)}"${sending === `rel:${key}` ? ' aria-busy="true"' : ""}><span>Release</span></button>`
        : a.unavailable
          ? `<span class="quiet butler-why">${esc(a.unavailable)}</span>`
          : `<button type="button" class="btn" data-butler-cmd="sum:${esc(key)}" data-butler-route="/butler/summon?user=${encodeURIComponent(a.username)}" data-butler-msg="Summoned" data-butler-user="${esc(a.username)}"${sending === `sum:${key}` ? ' aria-busy="true"' : ""}><span>Summon</span></button>`;
    const followBtn = allow && !data.following && !a.summoned
      ? `<button type="button" class="btn quietly" data-butler-cmd="fol:${esc(key)}" data-butler-route="/butler/follow?master=${encodeURIComponent(a.username)}" data-butler-msg="Following" data-butler-user="${esc(a.username)}"${sending === `fol:${key}` ? ' aria-busy="true"' : ""}><span>Follow</span></button>`
      : "";
    return `<li data-key="${esc(key)}">
      <div class="butler-main">
        <div><b class="priv">${esc(a.username)}</b>${a.class ? ` <small>${esc(a.class)}</small>` : ""}${where ? `<small>${where}</small>` : ""}</div>
        <div class="butler-state">${state}</div>
      </div>
      <div class="acts">${acts}${followBtn}</div>
    </li>`;
  }).join("");

  return `<h2 class="sr">Butler</h2>
    ${why ? `<p class="aside">${esc(why)}</p>` : ""}
    ${!data.enabled ? `<p class="aside warn">Butler is turned off. Enable ButlerV5 in Turu: Plugins › Butler.</p>` : ""}
    <section class="sheet panel" data-key="butler-head">
      <div class="title"><h2>Butler</h2>${masterSelect}</div>
      <p class="quiet">${data.server ? `On ${esc(data.server)} · ` : ""}${followers.length ? `Summoning ${plural(followers.length, "follower")}: ${followers.map(who).join(", ")}` : "Not summoning anyone."}</p>
      ${followingBanner}
      ${masterActs}
      ${followForm}
      ${saidHtml()}
    </section>
    <section class="sheet panel" data-key="butler-roster">
      <h2>Online accounts <small>${plural(accounts.length, "other account")}</small></h2>
      ${accounts.length ? `<ul class="fleet-list">${rows}</ul>` : `<p class="quiet">No other accounts are publishing Butler state on this machine right now.</p>`}
    </section>`;
}
