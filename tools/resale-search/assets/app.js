// resale-search window. Every text from a site is placed with textContent.
"use strict";

const $ = (id) => document.getElementById(id);
const S = { state: null, search: null, name: null, run: 0, shots: [], dupe: 0 };

function el(tag, attrs, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (k === "class") e.className = v;
    else if (k === "text") e.textContent = v;
    else if (k === "click") e.addEventListener("click", v);
    else e.setAttribute(k, v);
  }
  for (const k of kids) if (k != null) e.append(k);
  return e;
}

async function api(path, body, type) {
  let r;
  try {
    r = await fetch(path, { method: "POST", headers: { "X-Resale-Search": "1", "Content-Type": type || "application/json" }, body: type ? body : JSON.stringify(body || {}) });
  } catch (_) {
    throw new Error("The program is not running. Start it again with: resale ui");
  }
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(v.error || `The window answered ${r.status}.`);
  return v;
}

function say(id, text, kind) {
  $(id).textContent = text;
  $(id).className = "result" + (kind ? " " + kind : "");
}

/** Runs a button's work and shows its error in the given line. */
const act = (line, f) => async (e) => {
  if (e && e.preventDefault) e.preventDefault();
  try { await f(); } catch (x) { say(line, x.message, "bad"); }
};

const usd = (n) => "$" + n.toFixed(2);
const ext = { target: "_blank", rel: "noreferrer noopener" };

function price(id, name) {
  const t = $(id).value.trim().replace(/^\$/, "").replace(/,/g, "");
  if (!t) return null;
  const n = Number(t);
  if (!Number.isFinite(n) || n < 0) throw new Error(`${name} is not a price.`);
  return n;
}

/* ---------- prefs, same choices as the other windows ---------- */

function applyPrefs() {
  for (const [id, key, base] of [["pref-theme", "theme", "system"], ["pref-size", "size", "normal"]]) {
    const v = localStorage.getItem("resale-search." + key) || base;
    if (v === base) delete document.documentElement.dataset[key]; else document.documentElement.dataset[key] = v;
    $(id).value = v;
  }
}

/* ---------- the form ---------- */

const boxes = () => [...document.querySelectorAll("#sites input")];

function readForm() {
  const sites = boxes().filter((b) => b.checked).map((b) => b.value);
  if (!sites.length) throw new Error("Pick at least one site.");
  return { words: $("words").value.trim(), size: $("size").value.trim(), min: price("min", "Lowest"), max: price("max", "Highest"), sort: $("sort").value, sites };
}

function fillForm(s) {
  $("words").value = s.words;
  $("size").value = s.size;
  $("min").value = s.min ?? "";
  $("max").value = s.max ?? "";
  $("sort").value = s.sort;
  for (const b of boxes()) b.checked = s.sites.length ? s.sites.includes(b.value) : !b.dataset.off;
}

/* ---------- results ---------- */

function linkCard(l) {
  return el("div", { class: "card site" },
    el("h3", { text: l.name }),
    l.missing.length ? el("p", { class: "muted small", text: "Set on the site: " + l.missing.join(", ") + "." }) : null,
    l.note ? el("p", { class: "muted small", text: l.note }) : null,
    el("a", { class: "btn", href: l.url, ...ext, text: "Open " + l.name }));
}

function hitCard(h) {
  const known = h.shipping != null;
  const keep = el("button", { type: "button", class: "quiet", text: "Keep" });
  keep.addEventListener("click", act("keep-status", async () => {
    render(await api("/api/keep", { url: h.url, price: h.price, shipping: h.shipping, note: h.title }));
    keep.textContent = "Kept";
    keep.disabled = true;
  }));
  return el("div", { class: "card hit" },
    h.image ? el("img", { src: h.image, alt: "", loading: "lazy" }) : el("span"),
    el("div", {},
      el("a", { href: h.url, ...ext, text: h.title }),
      el("p", { class: "total", text: known ? usd(h.price + h.shipping) : usd(h.price) }),
      el("p", { class: "muted small", text: (known ? (h.shipping ? `${usd(h.price)} + ${usd(h.shipping)} shipping` : "Free shipping") : "Shipping not stated") + (h.condition ? " · " + h.condition : "") }),
      keep));
}

async function find(name) {
  const run = ++S.run;
  const s = readForm();
  const v = await api("/api/find", s);
  if (run !== S.run) return;
  S.search = s;
  S.name = name || null;
  say("status", "");
  $("out").hidden = false;
  $("out-h").textContent = [s.words, s.size].filter(Boolean).join(" ");
  $("open-all").textContent = v.links.length === 1 ? "Open " + v.links[0].name : `Open all ${v.links.length} sites`;
  $("links").replaceChildren(...v.links.map(linkCard));
  $("save-name").value = name || $("out-h").textContent;
  $("ebay").replaceChildren();
  const on = v.links.some((l) => l.id === "ebay");
  $("ebay-h").hidden = $("ebay-note").hidden = !on;
  $("out-h").focus();
  if (!on) return;
  $("ebay-note").textContent = "Asking eBay…";
  let e;
  try { e = await api("/api/ebay", s); } catch (x) { e = { error: x.message }; }
  if (run !== S.run) return;
  const hits = e.hits || [];
  $("ebay-note").textContent = e.off || e.error || (hits.length ? `${hits.length} pre-owned, Buy It Now` : "eBay has no pre-owned match.");
  $("ebay").replaceChildren(...hits.map(hitCard));
}

/* ---------- saved searches and kept listings ---------- */

function when(t) {
  if (!t) return "Not opened yet";
  const day = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
  const n = Math.round((day(new Date()) - day(new Date(t * 1000))) / 864e5);
  return "Opened " + (n <= 0 ? "today" : n === 1 ? "yesterday" : `${n} days ago`);
}

function savedRow(x) {
  const s = x.search;
  const bits = [[s.words, s.size].filter(Boolean).join(" "), s.min != null ? `from ${usd(s.min)}` : "", s.max != null ? `up to ${usd(s.max)}` : "", when(x.opened)];
  return el("li", { class: "row" },
    el("div", { class: "grow" }, el("strong", { text: x.name }), el("p", { class: "muted small", text: bits.filter(Boolean).join(" · ") })),
    el("div", { class: "actions" },
      el("button", { type: "button", text: "Open all", "aria-label": `Open all sites for ${x.name}`, click: act("status", async () => render(await api("/api/open", { search: s, name: x.name }))) }),
      el("button", { type: "button", class: "secondary", text: "Show", "aria-label": `Show ${x.name}`, click: act("status", () => { fillForm(s); return find(x.name); }) }),
      el("button", { type: "button", class: "danger", text: "Delete", "aria-label": `Delete ${x.name}`, click: act("status", async () => render(await api("/api/forget", { name: x.name }))) })));
}

function keptRow(k) {
  const known = k.shipping != null;
  return el("li", { class: "row" },
    el("div", { class: "grow" },
      el("a", { href: k.url, ...ext, text: k.note || k.url }),
      el("p", { class: "muted small", text: `${k.site} · ` + (known ? `${usd(k.price)} + ${usd(k.shipping)} shipping` : "shipping unknown") })),
    el("span", { class: "total", text: known ? usd(k.price + k.shipping) : usd(k.price) + " +" }),
    el("button", { type: "button", class: "danger", text: "Remove", "aria-label": `Remove ${k.note || k.url}`, click: act("keep-status", async () => render(await api("/api/drop", { url: k.url }))) }));
}

function render(v) {
  S.state = v;
  $("saved-box").hidden = !v.saved.length;
  $("saved").replaceChildren(...v.saved.map(savedRow));
  $("kept").replaceChildren(...(v.kept.length ? v.kept.map(keptRow) : [el("li", { class: "empty", text: "Nothing kept yet." })]));
}

/* ---------- TikTok to AliExpress and Temu ---------- */

const RUNG = { Exact: "All the strongest words and sizes", Trait: "Fewer words, for more results", Broad: "Just the kind of item" };
const ali = (q) => "https://www.aliexpress.com/wholesale?SearchText=" + encodeURIComponent(q.trim());
const temu = (q) => "https://www.temu.com/search_result.html?search_key=" + encodeURIComponent(q.trim());

async function addShots(files) {
  const run = S.dupe;
  await Promise.all([...files].map(async (f) => {
    const row = el("li", { text: `${f.name}: reading…` });
    $("shot-list").append(row);
    try {
      const t = (await api("/api/image", f, f.type || "application/octet-stream")).text.trim();
      if (run !== S.dupe) return;
      if (t) S.shots.push(t);
      row.textContent = `${f.name}: ${t ? t.replace(/\s+/g, " ").slice(0, 120) : "no text found."}`;
    } catch (e) {
      row.textContent = `${f.name}: ${e.message}`;
    }
  }));
}

function rung(r) {
  const input = el("input", { value: r.query, "aria-label": `${r.name} search words`, spellcheck: "false" });
  const a = el("a", { class: "btn", href: ali(r.query), ...ext, text: "AliExpress" });
  const t = el("a", { class: "btn", href: temu(r.query), ...ext, text: "Temu" });
  input.addEventListener("input", () => { a.href = ali(input.value); t.href = temu(input.value); });
  const resale = el("button", { type: "button", class: "secondary", text: "Resale sites", "aria-label": `Search resale sites for the ${r.name} words`, click: act("status", async () => {
    $("words").value = input.value.trim();
    await find();
  }) });
  return el("li", { class: "row" },
    el("div", { class: "grow" }, el("p", { class: "muted small", text: `${r.name}: ${RUNG[r.name] || ""}` }), input),
    el("div", { class: "actions" }, a, t, resale));
}

async function dupe() {
  const run = ++S.dupe;
  const v = await api("/api/dupe", { text: $("paste").value, screen: S.shots });
  if (run !== S.dupe) return;
  const c = v.craft;
  const notes = v.notes.map((n) => el("p", { class: "small", text: n }));
  for (const u of c.items) notes.push(el("p", {}, "AliExpress item linked: ", el("a", { href: u, ...ext, text: u })));
  if (!c.ladder.length) notes.push(el("p", { class: "note", text: "No product words found. A TikTok video link has none in it: the share text, the caption, a comment that names the item or a screenshot does." }));
  for (const [brand] of c.brands) notes.push(el("p", { class: "note", text: `Brand item (${brand}). These listings are not from the brand.` }));
  if (c.safety) notes.push(el("p", { class: "note", text: "Chargers, batteries, heaters, kids' items and cosmetics on these sites often lack US safety marks." }));
  $("dupe-notes").replaceChildren(...notes);
  $("ladder").replaceChildren(...c.ladder.map(rung));
  const facts = [["Sizes", c.specs], ["Price mentioned", c.prices], ["Category", c.hints]].filter((x) => x[1].length);
  $("clues").replaceChildren(...[...c.clues.map((l) => [l.label, l.words]), ...facts].flatMap(([k, w]) => [el("dt", { text: k }), el("dd", { text: w.join(k === "Sizes" ? ", " : " ") })]));
  $("dupe-out").hidden = false;
  say("dupe-status", "");
  const first = document.querySelector("#ladder input");
  if (first) first.focus();
}

function wireDupe() {
  $("dupe-form").addEventListener("submit", act("dupe-status", dupe));
  $("paste").addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) act("dupe-status", dupe)(e); });
  $("dupe-clear").addEventListener("click", () => {
    S.dupe++;
    S.shots = [];
    $("paste").value = $("shots").value = "";
    $("shot-list").replaceChildren();
    $("dupe-out").hidden = true;
    say("dupe-status", "");
    $("paste").focus();
  });
  $("shots").addEventListener("change", (e) => addShots(e.target.files));
  const drop = $("drop");
  drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
  drop.addEventListener("dragleave", () => drop.classList.remove("over"));
  const pictures = (l) => [...(l || [])].filter((f) => f.type.startsWith("image/"));
  drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); addShots(pictures(e.dataTransfer.files)); });
  document.addEventListener("paste", (e) => {
    const p = pictures(e.clipboardData && e.clipboardData.files);
    if (p.length) { e.preventDefault(); addShots(p); }
  });
}

document.addEventListener("DOMContentLoaded", async () => {
  wireDupe();
  applyPrefs();
  for (const [id, key] of [["pref-theme", "theme"], ["pref-size", "size"]]) {
    $(id).addEventListener("change", (e) => { localStorage.setItem("resale-search." + key, e.target.value); applyPrefs(); });
  }
  $("form").addEventListener("submit", act("status", () => find()));
  $("clear").addEventListener("click", () => {
    S.run++;
    fillForm({ words: "", size: "", min: null, max: null, sort: "newest", sites: [] });
    $("out").hidden = true;
    say("status", "");
    $("words").focus();
  });
  $("open-all").addEventListener("click", act("status", async () => render(await api("/api/open", { search: S.search, name: S.name }))));
  $("pictures").addEventListener("click", act("status", async () => render(await api("/api/open", { search: S.search, pictures: true }))));
  $("save-form").addEventListener("submit", act("status", async () => {
    const name = $("save-name").value.trim();
    render(await api("/api/save", { name, search: S.search }));
    S.name = name;
    say("status", `Saved as ${name}.`, "ok");
  }));
  $("keep-form").addEventListener("submit", act("keep-status", async () => {
    const p = price("k-price", "Price");
    if (p == null) throw new Error("Type the price.");
    render(await api("/api/keep", { url: $("k-url").value, price: p, shipping: price("k-ship", "Shipping"), note: $("k-note").value }));
    for (const id of ["k-url", "k-price", "k-ship", "k-note"]) $(id).value = "";
    say("keep-status", "");
    $("k-url").focus();
  }));
  $("close").addEventListener("click", async () => {
    try { await api("/api/close"); } catch (_) { /* already stopped */ }
    document.body.replaceChildren(el("main", { class: "card" }, el("p", { text: "resale-search is closed. Run resale ui to open it again." })));
  });
  await act("status", async () => {
    const v = await api("/api/state");
    $("version").textContent = "v" + v.version;
    $("sites").replaceChildren(...v.sites.map((s) => {
      const b = el("input", { type: "checkbox", value: s.id });
      b.checked = !s.off;
      if (s.off) b.dataset.off = "1";
      return el("label", {}, b, s.name);
    }));
    render(v);
  })();
  $("words").focus();
});

// Opened from another tool's window (?back=its port): a link back to it. Only a port on this PC is taken.
document.addEventListener("DOMContentLoaded", () => {
  const port = /^\d{4,5}$/.exec(new URLSearchParams(location.search).get("back") || "");
  if (!port) return;
  const a = document.createElement("a");
  a.href = "http://127.0.0.1:" + port[0] + "/";
  a.textContent = "\u2190 Back";
  a.className = "back";
  document.querySelector(".brand").prepend(a);
});
