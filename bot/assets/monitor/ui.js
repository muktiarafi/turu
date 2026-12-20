// What every part of the page uses: text, time, icons, patching, questions and toasts.

export const $ = s => document.querySelector(s);

/** Text for markup. Every name, script, map and message goes through it: other machines send them. */
export const esc = s => String(s ?? "").replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

export const fmt = n => Number(n ?? 0).toLocaleString();
/** "2.3M", for where the exact figure has no room. */
export const brief = n => Intl.NumberFormat([], { notation: "compact", maximumFractionDigits: 1 }).format(n ?? 0);
export const plural = (n, one, many = `${one}s`) => `${fmt(n)} ${n === 1 ? one : many}`;
export const clock = s => s == null ? "–" : [s / 3600, s / 60 % 60, s % 60].map((n, i) => String(Math.floor(Math.max(0, n))).padStart(i ? 2 : 1, "0")).join(":");
export const short = at => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
export const exact = at => new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
/** "24 min", "3 h", "2 d". */
export function span(ms) {
  const m = Math.max(0, Math.floor(ms / 60000));
  return m < 1 ? "under a minute" : m < 120 ? `${m} min` : m < 2880 ? `${Math.floor(m / 60)} h` : `${Math.floor(m / 1440)} d`;
}

export const icon = name => `<svg class="i" aria-hidden="true"><use href="#i-${name}"/></svg>`;

export const store = {
  get(k) { try { return localStorage.getItem(k); } catch { return null; } },
  set(k, v) { try { v == null ? localStorage.removeItem(k) : localStorage.setItem(k, v); } catch { /* private browsing */ } },
  list(k) { try { const v = JSON.parse(this.get(k) ?? "[]"); return Array.isArray(v) ? v : []; } catch { return []; } },
};

/** A bar filled to `share` (0 to 1). SVG, since the page's policy allows no inline style. */
export function bar(share, kind, label = "") {
  const w = Math.max(0, Math.min(100, (share || 0) * 100)).toFixed(1);
  return `<svg class="bar ${kind}" viewBox="0 0 100 8" preserveAspectRatio="none" ${label ? `role="img" aria-label="${esc(label)}"` : 'aria-hidden="true"'}><rect width="${w}" height="8"/></svg>`;
}

// Patching -----------------------------------------------------------------------------------

/**
 * Makes `el`'s content `html`, changing only what differs, so focus, scroll, selection and hover
 * live through the updates that come every second. Elements with `data-key` keep their identity
 * when they move; `data-live` ones are filled by someone else; a field with `data-keep` keeps what
 * was typed.
 */
export function patch(el, html) {
  if (el.patched === html) return;
  el.patched = html;
  const next = document.createElement("template");
  next.innerHTML = html;
  const focused = document.activeElement;
  children(el, next.content);
  // One that only moved, since what stood before it is gone, lost its focus on the way.
  if (focused !== document.activeElement && focused !== document.body && el.contains(focused)) focused.focus({ preventScroll: true });
}
const keyOf = n => n.nodeType === 1 ? n.getAttribute("data-key") : null;
const same = (a, b) => a.nodeType === b.nodeType && a.nodeName === b.nodeName && keyOf(a) === keyOf(b);
function children(from, to) {
  let at = from.firstChild;
  for (const want of [...to.childNodes]) {
    let have = at;
    const key = keyOf(want);
    if (key != null && !(have && same(have, want))) {
      // Only among those not placed yet: two with one key are two elements.
      have = at;
      while (have && !same(have, want)) have = have.nextSibling;
      if (have) from.insertBefore(have, at);
    }
    if (have && same(have, want)) {
      node(have, want);
      at = have.nextSibling;
    } else {
      from.insertBefore(want, at);
    }
  }
  while (at) { const next = at.nextSibling; at.remove(); at = next; }
}
function node(have, want) {
  if (have.nodeType !== 1) {
    if (have.nodeValue !== want.nodeValue) have.nodeValue = want.nodeValue;
    return;
  }
  for (const { name } of [...have.attributes]) if (!want.hasAttribute(name)) have.removeAttribute(name);
  for (const { name, value } of want.attributes) if (have.getAttribute(name) !== value) have.setAttribute(name, value);
  if (want.hasAttribute("data-live")) return;
  children(have, want);
  if (/^(INPUT|SELECT|TEXTAREA)$/.test(have.nodeName) && !want.hasAttribute("data-keep")) {
    if (have.type === "checkbox") have.checked = want.checked;
    else if (have !== document.activeElement && have.value !== want.value) have.value = want.value;
  }
}

// Questions and toasts -----------------------------------------------------------------------

/** A character's or account's name: it blurs in streamer mode. */
export const who = name => `<b class="priv">${esc(name)}</b>`;

/** Asks before something that's hard to undo; answers whether to go on. `html` is markup, so a name in it can blur. */
export function ask(title, html, ok, danger = false) {
  const dialog = $("#askDialog");
  if (dialog.open) return Promise.resolve(false);
  $("#askTitle").textContent = title;
  $("#askText").innerHTML = html;
  $("#askOk").textContent = ok;
  $("#askOk").className = `btn ${danger ? "dan" : "pri"}`;
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise(done => dialog.addEventListener("close", () => done(dialog.returnValue === "ok"), { once: true }));
}

/** Asks for what a command needs: `fields` are the markup of its inputs. Answers them by name, trimmed (a checkbox: whether it's ticked), or null when it was cancelled. */
export function fill(title, html, fields, ok) {
  const dialog = $("#fillDialog"), form = dialog.querySelector("form");
  if (dialog.open) return Promise.resolve(null);
  $("#fillTitle").textContent = title;
  $("#fillText").innerHTML = html;
  $("#fillFields").innerHTML = fields;
  $("#fillOk").textContent = ok;
  dialog.returnValue = "";
  dialog.showModal();
  $("#fillFields input")?.focus();
  return new Promise(done => dialog.addEventListener("close", () => done(dialog.returnValue === "ok"
    ? Object.fromEntries([...form.querySelectorAll("input, select")].map(i => [i.name, i.type === "checkbox" ? i.checked : i.value.trim()])) : null), { once: true }));
}

/** `text` is shown as text, after the `name` it's about. */
export function toast(text, { name = "", bad = false } = {}) {
  const el = document.createElement("div");
  el.className = `toast ${bad ? "bad" : "ok"}`;
  el.innerHTML = `<i class="dot"></i><span>${name ? `${who(name)} ` : ""}${esc(text)}</span>`;
  $("#toasts").append(el);
  setTimeout(() => el.remove(), bad ? 8000 : 4000);
}

export async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
    toast("Copied.");
  } catch {
    // Browsers give the clipboard only to HTTPS and localhost pages.
    toast("The browser didn't allow copying: select the text and copy it yourself.", { bad: true });
  }
}
