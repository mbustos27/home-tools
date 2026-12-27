// tok-dupe window. Every text from a caption or screenshot is placed with textContent.
"use strict";

const $ = (id) => document.getElementById(id);
const S = { shots: [], busy: false };

function el(tag, attrs, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (k === "class") e.className = v;
    else if (k === "text") e.textContent = v;
    else e.setAttribute(k, v);
  }
  for (const k of kids) if (k != null) e.append(k);
  return e;
}

async function api(path, body, type) {
  const r = await fetch(path, {
    method: "POST",
    headers: { "X-Tok-Dupe": "1", "Content-Type": type || "application/json" },
    body: type ? body : JSON.stringify(body || {}),
  });
  let v = {};
  try { v = await r.json(); } catch (_) { /* not JSON */ }
  if (!r.ok || v.error) throw new Error(v.error || `The window answered ${r.status}.`);
  return v;
}

const ali = (q) => "https://www.aliexpress.com/wholesale?SearchText=" + encodeURIComponent(q.trim());
const temu = (q) => "https://www.temu.com/search_result.html?search_key=" + encodeURIComponent(q.trim());

function setStatus(text, kind) {
  const s = $("status");
  s.textContent = text;
  s.className = "result" + (kind ? " " + kind : "");
}

/* ---------- prefs, same keys and choices as the other windows ---------- */

function applyPrefs() {
  const t = localStorage.getItem("tok-dupe.theme") || "system";
  const z = localStorage.getItem("tok-dupe.size") || "normal";
  if (t === "system") delete document.documentElement.dataset.theme; else document.documentElement.dataset.theme = t;
  if (z === "normal") delete document.documentElement.dataset.size; else document.documentElement.dataset.size = z;
  $("pref-theme").value = t;
  $("pref-size").value = z;
}

/* ---------- screenshots ---------- */

async function addShots(files) {
  for (const f of files) {
    const row = el("li", { text: `${f.name}: reading…` });
    $("shot-list").append(row);
    try {
      const v = await api("/api/image", f, f.type || "application/octet-stream");
      const t = (v.text || "").trim();
      if (t) {
        S.shots.push(t);
        row.textContent = `${f.name}: ${t.replace(/\s+/g, " ").slice(0, 120)}`;
      } else {
        row.textContent = `${f.name}: no text found.`;
      }
    } catch (e) {
      row.textContent = `${f.name}: ${e.message}`;
      row.className = "error-line";
    }
  }
}

/* ---------- results ---------- */

function rungCard(r, i) {
  const input = el("input", { type: "text", value: r.query, "aria-label": `${r.name} search words` });
  const a = el("a", { href: ali(r.query), target: "_blank", rel: "noreferrer noopener", class: "btn" }, "AliExpress");
  const t = el("a", { href: temu(r.query), target: "_blank", rel: "noreferrer noopener", class: "btn secondary" }, "Temu");
  input.addEventListener("input", () => {
    a.href = ali(input.value);
    t.href = temu(input.value);
  });
  return el("li", { class: "card rung" },
    el("div", { class: "rung-head" }, el("span", { class: "pill info", text: `${i + 1}. ${r.name}` }), el("span", { class: "muted small", text: RUNG_HELP[r.name] || "" })),
    input,
    el("div", { class: "actions" }, a, t));
}

const RUNG_HELP = {
  Exact: "All the strongest words and sizes",
  Trait: "Fewer words, for more results",
  Broad: "Just the kind of item",
};

function show(v) {
  const c = v.craft;
  $("out").hidden = false;
  $("notes").replaceChildren(...v.notes.map((n) => el("li", { text: n })));
  $("items").replaceChildren(...c.items.map((u) =>
    el("p", { class: "card" }, "AliExpress item linked: ", el("a", { href: u, target: "_blank", rel: "noreferrer noopener", text: u }))));
  if (c.ladder.length) {
    $("ladder").replaceChildren(...c.ladder.map(rungCard));
  } else {
    $("ladder").replaceChildren(el("li", { class: "stale-note", text: "No product words found. A TikTok video link has none in it: paste the share text or caption, a comment that names the item, or add a screenshot of the product." }));
  }
  const warn = [];
  for (const [brand] of c.brands) warn.push(el("p", { class: "stale-note", text: `Brand item (${brand}). These listings are not from the brand.` }));
  if (c.safety) warn.push(el("p", { class: "stale-note", text: "Chargers, batteries, heaters, kids' items and cosmetics on these sites often lack US safety marks." }));
  $("warn").replaceChildren(...warn);
  const dl = [];
  for (const l of c.clues) dl.push(el("dt", { text: l.label }), el("dd", { text: l.words.join(" ") }));
  $("clues").replaceChildren(...dl);
  const facts = [];
  if (c.specs.length) facts.push("Sizes: " + c.specs.join(", "));
  if (c.prices.length) facts.push("Price mentioned: " + c.prices.join(", "));
  if (c.hints.length) facts.push("Category: " + c.hints.join(", "));
  $("facts").textContent = facts.join(" · ");
  $("ali").textContent = v.aliStatus || "";
}

async function find() {
  if (S.busy) return;
  const text = $("paste").value;
  if (!text.trim() && !S.shots.length) {
    setStatus("Paste a link, share text or caption, or add a screenshot.", "bad");
    $("paste").focus();
    return;
  }
  S.busy = true;
  $("find").disabled = true;
  setStatus("Reading…");
  try {
    show(await api("/api/craft", { text, screen: S.shots }));
    setStatus("");
    const first = document.querySelector("#ladder input");
    if (first) first.focus();
  } catch (e) {
    setStatus(e.message, "bad");
  } finally {
    S.busy = false;
    $("find").disabled = false;
  }
}

function clearAll() {
  $("paste").value = "";
  $("shots").value = "";
  $("shot-list").replaceChildren();
  S.shots = [];
  $("out").hidden = true;
  setStatus("");
  $("paste").focus();
}

document.addEventListener("DOMContentLoaded", async () => {
  applyPrefs();
  $("pref-theme").addEventListener("change", (e) => { localStorage.setItem("tok-dupe.theme", e.target.value); applyPrefs(); });
  $("pref-size").addEventListener("change", (e) => { localStorage.setItem("tok-dupe.size", e.target.value); applyPrefs(); });
  $("find").addEventListener("click", find);
  $("clear").addEventListener("click", clearAll);
  $("paste").addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) find(); });
  $("shots").addEventListener("change", (e) => addShots([...e.target.files]));
  const drop = $("drop");
  drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
  drop.addEventListener("dragleave", () => drop.classList.remove("over"));
  drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); addShots([...e.dataTransfer.files].filter((f) => f.type.startsWith("image/"))); });
  // A screenshot pasted with Ctrl+V anywhere on the page is read too.
  document.addEventListener("paste", (e) => {
    const imgs = [...(e.clipboardData?.files || [])].filter((f) => f.type.startsWith("image/"));
    if (imgs.length) { e.preventDefault(); addShots(imgs); }
  });
  $("close").addEventListener("click", async () => {
    try { await api("/api/close"); } catch (_) { /* already stopped */ }
    document.body.replaceChildren(el("main", { class: "card" }, el("p", { text: "tok-dupe is closed. Run tok ui to open it again." })));
  });
  try {
    const r = await fetch("/api/info");
    const v = await r.json();
    $("version").textContent = "v" + v.version;
  } catch (_) { /* version is decoration */ }
});
