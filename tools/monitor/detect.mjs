// Runs Impeccable's detector on Turu Monitor & Control as it's drawn: the demo's made-up bots, in
// a Chrome of its own with an empty profile, every view at desktop and phone size, light and dark.
//
//   node tools/monitor/detect.mjs [view...]     # all of them, those named, or those whose name has one of these
//   ... --sizes=360x800,1000x800                # at these sizes instead
//   ... --bot=Kestrelle                         # with another bot of the demo's open
//   ... --demo=--locked                         # with a flag of the demo's (bot/examples/monitor_demo.rs)
//
// Prints each finding once with the views it's in, and leaves a picture and the detector's JSON
// per view in tools/monitor/out/. Exits 0 when nothing but ACCEPTED was found, 2 when something
// was, 1 when it couldn't run. Needs Node 22, Chrome (or CHROME=<binary>) and the Impeccable skill
// (the repo's .claude/skills, then ~/.claude/skills, or IMPECCABLE=<launcher>). Why not
// `impeccable detect <file>` or `<url>`: docs/MONITOR_CONTROL_DESIGN.md, "Checking a change".

import { execFile, spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** Findings that are the design, and why. */
const ACCEPTED = new Map([["flat-type-hierarchy", "the compact scale of a control screen: weight separates the headings"]]);

const flag = name => process.argv.find(a => a.startsWith(`--${name}=`))?.slice(name.length + 3);
const SIZES = flag("sizes")?.split(",").map(s => s.split("x").map(Number)) ?? [[1440, 900], [390, 844]];
// What's done on the page to get to each view, in the page: `until(selector)`, `click(selector)`.
const bot = (tab, name = flag("bot") ?? "Questwalker") => `(await until('#list [data-open]')); [...document.querySelectorAll('#list [data-open]')].find(b => b.textContent === '${name}').click(); await click('[data-tab=${tab}]');`;
const picker = `${bot("scripts")} await click('#botBody [data-do=picker]'); await click('#pickerList li:nth-child(2) button');`;
const several = `for (const n of ['Questwalker', 'Miravane']) await click('[aria-label="Select ' + n + '"]');`;
const control = `${bot("control")} await until('[data-skill="1"]:enabled'); await until('.more-options'); await until('#move option[value=m1]');`;
const vault = `${bot("vault")} await until('.items li'); await until('.sets :is(.btn, .set)');`;
const chat = `${bot("chat")} await until('.feed li');`;
const notify = "await until('#list [data-open]'); await click('#notify');";
const change = (field, value) => `{ const f = await until('${field}'); f.value = '${value}'; f.dispatchEvent(new Event('change', { bubbles: true })); await sleep(300); }`;
const VIEWS = [
  { name: "bots", steps: "await until('#list [data-open]');" },
  { name: "launch", steps: "await click('a[href=\"#/launch\"]'); await until('#launch .fleet-list li');" },
  { name: "queue", steps: "await fetch('/api/host/army-queue/stop', { method: 'POST' }); await click('a[href=\"#/queue\"]'); await until('[data-queue=start]');" },
  { name: "queue-running", steps: "await fetch('/api/host/army-queue/stop', { method: 'POST' }); await click('a[href=\"#/queue\"]'); await click('[data-queue=start]'); await until('.queue-bar');" },
  { name: "butler", steps: "await click('a[href=\"#/butler\"]'); await until('#butler .fleet-list li');" },
  { name: "machines", steps: "await click('a[href=\"#/machines\"]');" },
  { name: "pick-menu", steps: "await until('#list [data-open]'); const s = document.querySelector('#select'); if (s && getComputedStyle(s).display !== 'none') await click('#select'); await click('#pickMenuBtn'); await until('#pickMenu .item');" },
  ...["overview", "control", "scripts", "log"].map(tab => ({ name: tab, steps: bot(tab) })),
  { name: "scripts-playlist", steps: `${bot("scripts")} await click('[data-scripts-tab=playlist]'); await until('.sched-row');` },
  { name: "bot-menu", steps: `${bot("overview")} await click('#botMenuBtn'); await until('#botMenu .item');` },
  { name: "control-options", steps: `${control} await click('.more-options'); document.querySelector('.more-options').scrollIntoView();` },
  { name: "control-refused", steps: `${control} await click('[data-skill="2"]'); document.querySelector('.skills').scrollIntoView({ block: 'center' });` },
  { name: "control-join", steps: `${control} const map = document.querySelector('[data-form=map]'); map.focus(); map.value = 'battleon-1234'; map.dispatchEvent(new Event('input', { bubbles: true })); await sleep(300);` },
  { name: "control-account", steps: `${control} document.querySelector('#botBody').scrollTop = 1e6;` },
  { name: "control-raw-packet", steps: `${control} await click('[data-do=raw-packet]'); const inp = await until('#rawPacket [data-raw=packet]'); inp.value = '%xt%zm%cmd%1%veryLongPacketArgumentNameForMobileEllipsisCheck%9999%'; inp.dispatchEvent(new Event('input', { bubbles: true })); await click('#rawPacket .pri'); await until('.raw-hist li'); document.querySelector('.raw-packet').scrollIntoView({ block: 'center' });` },
  { name: "diagnostics", steps: `${control} await click('[data-skill="2"]'); await click('button[popovertarget=menu]'); await click('[data-do=journal]'); await until('#journalMeta .state');` },
  { name: "vault", steps: vault },
  { name: "vault-question", steps: `${vault} await click('[data-act="equip 1001"]'); await until('.stops'); document.querySelector('.stops').scrollIntoView({ block: 'center' });` },
  { name: "vault-bank", steps: `${vault} await click('[data-vault-tab=bank]'); await until('.items li');` },
  { name: "vault-drops", steps: `${vault} await click('[data-vault-tab=drops]'); await click('[data-act="take-all"]');` },
  { name: "vault-quests", steps: `${vault} await click('[data-vault-tab=quests]'); await click('[data-act="hand-in 869"]'); await until('.choose'); const id = document.querySelector('[data-vault=quest]'); id.value = '2857'; id.dispatchEvent(new Event('input', { bubbles: true })); await click('#quest .btn'); await until('[data-key=found]');` },
  { name: "vault-offline", steps: bot("vault", "Wrenlow") },
  { name: "vault-save", steps: `${vault} await click('[data-act=save]');` },
  { name: "chat", steps: chat },
  { name: "chat-whisper", steps: `${chat} await click('.feed .whisper .from'); const line = document.querySelector('#sayText'); line.value = '/ww hi'; line.dispatchEvent(new Event('input', { bubbles: true })); await click('#say .pri');` },
  { name: "chat-above", steps: `${chat} document.querySelector('#feed').scrollTop = 0; await until('.latest');` },
  { name: "chat-empty", steps: `${bot("chat", "Ashenfold")} await until('#feed .quiet');` },
  { name: "chat-unavailable", steps: `${bot("chat", "Kestrelle")} await until('.section.chat > .quiet');` },
  { name: "chat-offline", steps: `${bot("chat", "Wrenlow")} await until('#botBody .quiet');` },
  { name: "notifications", steps: notify },
  { name: "notifications-insecure", steps: `Object.defineProperty(window, 'isSecureContext', { value: false }); ${notify}` },
  { name: "notifications-on", steps: `${notify} await click('#notifyOn'); await until('#tell-drops'); await click('[data-do=notify-test]'); ${change("#tell-drops", "list")}` },
  { name: "notifications-bots", steps: `${notify} await click('#notifyOn'); ${change("#who-Duskwarden", "own")} ${change("#who-Miravane", "none")} document.querySelector('.own').scrollIntoView({ block: 'center' });` },
  { name: "bot-muted", steps: `${notify} await click('#notifyOn'); await click('[data-do=notify-close]'); ${bot("overview")} await click('[data-do=quiet-bot]');` },
  { name: "loadout-dialog", steps: `${several} await click('#bulkMoreButton'); await click('[data-bulk="/loadout/equip"]'); await until('#fillLacks');` },
  { name: "more-menu", steps: `${several} await click('#bulkMoreButton');` },
  { name: "join-dialog", steps: `${several} await click('#bulkMoreButton'); await click('[data-bulk="/map/join"]');` },
  { name: "picker", steps: picker },
  { name: "start-options", steps: `await until('#needs [data-command="/script/start"]'); await click('#needs [data-command="/script/start"]'); await until('#startOptionsDialog[open] #startOptionsForm .option');` },
  { name: "question", steps: `${picker} await click('[data-do=picker-start]');` },
  {
    name: "several",
    desktop: true,
    steps: `${several}
      await click('[data-bulk="/script/load"]'); await click('#pickerList li:nth-child(2) button'); await click('[data-do=picker-start]');`,
  },
];
const HELPERS = `const sleep = ms => new Promise(r => setTimeout(r, ms));
  const until = async s => { for (let i = 0; i < 100; i++) { const e = document.querySelector(s); if (e) return e; await sleep(100); } throw new Error('never came: ' + s); };
  const click = async s => { (await until(s)).click(); await sleep(300); };`;

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const out = path.join(root, "tools/monitor/out");
const sleep = ms => new Promise(r => setTimeout(r, ms));
const firstOf = (what, candidates) => {
  const found = candidates.find(c => c && fs.existsSync(c));
  if (!found) throw new Error(`no ${what}: looked at ${candidates.filter(Boolean).join(", ")}`);
  return found;
};
const freePort = () => new Promise((done, fail) => {
  const s = net.createServer().once("error", fail);
  s.listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => done(port)); });
});
/** Tries `f` until it gives something; a build may come first. */
async function eventually(what, seconds, alive, f) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(250)) {
    if (alive.exitCode != null) throw new Error(`${what} stopped (exit ${alive.exitCode})`);
    const got = await Promise.resolve().then(f).catch(() => null);
    if (got) return got;
  }
  throw new Error(`${what} didn't start in ${seconds} s`);
}

/** A DevTools session with the page. */
async function attach(address) {
  const ws = new WebSocket(address), waiting = new Map();
  await new Promise((done, fail) => { ws.onopen = done; ws.onerror = () => fail(new Error("couldn't reach Chrome")); });
  let n = 0;
  ws.onmessage = e => { const m = JSON.parse(e.data); waiting.get(m.id)?.(m); waiting.delete(m.id); };
  const send = async (method, params = {}) => {
    const m = await new Promise(done => { waiting.set(++n, done); ws.send(JSON.stringify({ id: n, method, params })); });
    if (m.error) throw new Error(`${method}: ${m.error.message}`);
    return m.result;
  };
  const run = async steps => {
    const r = await send("Runtime.evaluate", { expression: `(async () => { ${HELPERS} ${steps} })()`, awaitPromise: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  };
  return { send, run, close: () => ws.close() };
}

/** The detector's findings on the page open behind `port`. */
const detect = (launcher, port) => new Promise((done, fail) => {
  execFile(launcher, ["detect", "--json", "--cdp", String(port)], { cwd: root, timeout: 120_000, maxBuffer: 1 << 26 }, (e, stdout, stderr) => {
    // 2 is "found something".
    if (e && e.code !== 2) return fail(new Error(`impeccable detect: ${stderr.trim() || e.message}`));
    try { done(JSON.parse(stdout)); } catch { fail(new Error(`impeccable detect gave no JSON: ${stdout.slice(0, 200)}`)); }
  });
});

const started = [], profile = fs.mkdtempSync(path.join(os.tmpdir(), "turu-monitor-detect-"));
async function main() {
  const asked = process.argv.slice(2).filter(a => !a.startsWith("--")), names = VIEWS.map(v => v.name);
  const views = VIEWS.filter(v => !asked.length || asked.some(a => names.includes(a) ? v.name === a : v.name.includes(a)));
  if (!views.length) throw new Error(`no such view: they are ${VIEWS.map(v => v.name).join(", ")}`);
  const skill = ".claude/skills/impeccable/scripts/impeccable";
  const launcher = firstOf("Impeccable skill", [process.env.IMPECCABLE, path.join(root, skill), path.join(os.homedir(), skill)]);
  const chrome = firstOf("Chrome", [
    process.env.CHROME, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser",
  ]);

  // Built first, so that stopping it stops the demo itself and not a cargo around it.
  await new Promise((done, fail) => spawn("cargo", ["build", "-q", "-p", "turu_bot", "--example", "monitor_demo"], { cwd: root, stdio: "inherit" })
    .once("error", fail).once("exit", code => code ? fail(new Error("the demo doesn't build")) : done()));
  const target = path.resolve(root, process.env.CARGO_TARGET_DIR ?? "target");
  const port = await freePort(), page = `http://127.0.0.1:${port}/`;
  const demo = spawn(path.join(target, "debug/examples/monitor_demo"), [String(port), ...(flag("demo")?.split(",") ?? [])], { cwd: root, stdio: "ignore" });
  started.push(demo);
  await eventually("the demo", 20, demo, async () => (await fetch(page)).ok);

  const browser = spawn(chrome, ["--headless=new", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", "about:blank"], { stdio: "ignore" });
  started.push(browser);
  const devtools = await eventually("Chrome", 30, browser, () => Number(fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]));
  const tab = await eventually("Chrome's page", 10, browser, async () => (await (await fetch(`http://127.0.0.1:${devtools}/json`)).json()).find(p => p.type === "page"));
  const cdp = await attach(tab.webSocketDebuggerUrl);
  // Answered beforehand: nobody is there to click Allow.
  await cdp.send("Browser.grantPermissions", { origin: page.slice(0, -1), permissions: ["notifications"] });

  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  const found = new Map();
  let scanned = 0;
  for (const [width, height] of SIZES) for (const scheme of ["light", "dark"]) for (const view of views) {
    if (view.desktop && width < 760) continue;
    const id = `${view.name}-${width}-${scheme}`;
    await cdp.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: width < 760 });
    // Before the page loads: changed on an open page, colours are measured halfway through a transition.
    await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
    // By way of a blank page, or an address that differs only after the # wouldn't load again.
    // What a view chose (notifications, a muted bot) isn't there for the next.
    await cdp.send("Storage.clearDataForOrigin", { origin: page.slice(0, -1), storageTypes: "local_storage" });
    await cdp.send("Page.navigate", { url: "about:blank" });
    await sleep(200);
    await cdp.send("Page.navigate", { url: page });
    await sleep(500);
    await cdp.run(`${view.steps} await sleep(1200);`).catch(e => { throw new Error(`${id}: ${e.message}`); });
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(out, `${id}.png`), Buffer.from(data, "base64"));
    const findings = await detect(launcher, devtools);
    fs.writeFileSync(path.join(out, `${id}.json`), JSON.stringify(findings, null, 2));
    for (const f of findings) {
      const key = `${f.antipattern}${f.advisory ? " (advisory)" : ""}: ${f.snippet}\n    ${f.selector ?? ""}`;
      found.set(key, { rule: f.antipattern, views: [...(found.get(key)?.views ?? []), id] });
    }
    scanned++;
    process.stderr.write(`${id}: ${findings.length}\n`);
  }
  cdp.close();

  const open = [...found].filter(([, f]) => !ACCEPTED.has(f.rule));
  for (const [key, f] of open) console.log(`${key}\n    in ${f.views.join(", ")}`);
  for (const [rule, why] of ACCEPTED) if ([...found.values()].some(f => f.rule === rule)) console.log(`accepted: ${rule} (${why})`);
  console.log(`${scanned} views, ${open.length} findings. Pictures and JSON: tools/monitor/out/`);
  return open.length ? 2 : 0;
}

let code = 1;
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => { for (const p of started) p.kill(); process.exit(1); });
try { code = await main(); } catch (e) { console.error(`detect: ${e.message}`); }
for (const p of started) {
  if (p.exitCode != null) continue;
  const gone = new Promise(done => p.once("exit", done));
  p.kill();
  await Promise.race([gone, sleep(5000)]);
}
fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
process.exit(code);
