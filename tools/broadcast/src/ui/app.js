"use strict";
// Every value reaches the page as text (textContent), never as markup.
const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined && text !== null) e.textContent = text;
  return e;
};
const state = { data: null, project: "all", sort: "recent", q: "", worktrees: false, page: "folders", folder: "", history: false, run: 0 };
const shown = (list) => (state.worktrees ? list : list.filter((f) => !f.worktree));

async function get(path) {
  const r = await fetch(path, { headers: { "X-Broadcast": "1" } });
  if (!r.ok) throw new Error("the server answered " + r.status);
  const v = await r.json();
  if (v.error) throw new Error(v.error);
  return v;
}

function applyPrefs() {
  for (const [id, key, base] of [["pref-theme", "theme", "system"], ["pref-size", "size", "normal"]]) {
    const v = localStorage.getItem("broadcast." + key) || base;
    if (v === base) delete document.documentElement.dataset[key]; else document.documentElement.dataset[key] = v;
    $(id).value = v;
  }
}

/* ---------- release check ---------- */

const plural = (n, one, many) => n + " " + (n === 1 ? one : many);

function renderCheck() {
  const box = el("div", "stack");
  const form = el("form", "ask");
  const pick = el("select");
  pick.setAttribute("aria-label", "Folder");
  const names = state.data.projects.filter((p) => state.project === "all" || p.key === state.project).flatMap((p) => shown(p.folders)).filter((f) => f.branch !== "(missing)").map((f) => f.name).sort((a, b) => a.localeCompare(b));
  for (const n of names) pick.append(new Option(n, n));
  if (names.includes(state.folder)) pick.value = state.folder;
  const past = el("input");
  past.type = "checkbox";
  past.checked = state.history;
  const label = el("label", "check");
  label.append(past, " Also every earlier commit");
  const go = el("button", "", "Check");
  form.append(pick, label, go);
  const out = el("div", "stack");
  out.setAttribute("role", "status");
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const run = ++state.run;
    state.folder = pick.value;
    state.history = past.checked;
    go.disabled = true;
    out.replaceChildren(el("p", "muted", "Reading " + pick.value + "..."));
    let shownNow;
    try { shownNow = found(await get("/api/check?folder=" + encodeURIComponent(pick.value) + (past.checked ? "&history=1" : ""))); }
    catch (x) { shownNow = [el("p", "", "Not checked: " + x.message)]; }
    go.disabled = false;
    if (run === state.run) out.replaceChildren(...shownNow);
  });
  box.append(el("p", "muted", "Looks for keys, passwords, personal details and this PC's paths in what git would publish. Nothing is changed or sent."), form, out);
  if (!names.length) form.replaceChildren(el("p", "muted", "This project has no folder here."));
  $("view").replaceChildren(box);
}

function found(v) {
  const scanned = plural(v.files_scanned, "file", "files") + (v.commits_scanned ? " and " + plural(v.commits_scanned, "commit", "commits") : "");
  const out = [el("p", "", (v.new_findings ? plural(v.new_findings, "finding", "findings") : v.unreadable ? "No findings in what could be read" : "No findings") + " in " + scanned + ".")];
  if (v.accepted_findings) out.push(el("p", "muted", plural(v.accepted_findings, "finding was", "findings were") + " accepted earlier and not shown."));
  if (v.not_scanned.length) out.push(el("p", "muted", "Not scanned: " + v.not_scanned.slice(0, 5).map((s) => s.path + " (" + s.reason + ")").join(", ") + (v.not_scanned.length > 5 ? ", and " + (v.not_scanned.length - 5) + " more" : "") + "."));
  if (!v.personal_terms) out.push(el("p", "muted", "No personal terms are set. broadcast scrub init makes the file for them."));
  if (!v.findings.length) return out;
  const t = el("table", "found");
  const row = (cell, xs) => { const r = el("tr"); for (const x of xs) r.append(el(cell, "", x)); return r; };
  t.append(row("th", ["Level", "What", "Where"]));
  const shownRows = v.findings.slice(0, 200);
  for (const f of shownRows) t.append(row("td", [f.severity, f.rule + ": " + f.preview, (f.commit ? "commit " + f.commit + ", " : "") + f.path + (f.line ? ", line " + f.line : "") + (f.occurrences > 1 ? " (" + f.occurrences + " times)" : "")]));
  out.push(t);
  if (v.findings.length > shownRows.length) out.push(el("p", "muted", "The first 200 of " + v.findings.length + " are shown. broadcast scrub scan lists all of them."));
  return out;
}

/* ---------- usage limits ---------- */

const words = (s) => s.replace(/-/g, " ");
const clock = (s) => { const d = new Date(s); return isNaN(d) ? s : d.toLocaleString([], { dateStyle: "medium", timeStyle: "short" }); };

async function renderWatchdog() {
  const run = ++state.run;
  $("view").replaceChildren(el("p", "muted", "Reading..."));
  let v;
  try { v = await get("/api/watchdog"); } catch (x) { v = null; if (run === state.run) $("view").replaceChildren(el("p", "", "Could not read the records: " + x.message)); }
  if (!v || run !== state.run) return;
  const box = el("div", "stack");
  box.append(el("p", "muted", "What the usage-limit watchdog recorded for each long Claude run, newest first."));
  if (!v.sessions.length) box.append(el("p", "empty", "The watchdog has no records."));
  for (const s of v.sessions) {
    const c = el("article", "card");
    if (s.error) { c.append(el("div", "folder", s.file), el("div", "meta", s.error)); box.append(c); continue; }
    const counts = {};
    for (const a of s.agents) counts[a.state] = (counts[a.state] || 0) + 1;
    c.append(el("div", "folder", s.project || "No project name"));
    c.append(el("div", "meta", "Last change " + clock(s.updated) + "  |  " + plural(s.agents.length, "agent", "agents") + (s.agents.length ? ": " + Object.entries(counts).map(([k, n]) => n + " " + words(k)).join(", ") : "")));
    if (s.wake) c.append(el("div", "meta", (s.wake.handled_at ? "Woke " + clock(s.wake.handled_at) : "Wakes " + clock(s.wake.wake_at)) + ", for the limit that resets " + clock(s.wake.for_reset)));
    if (s.tripped) c.append(el("div", "meta", "Stopped by its own guard: usage rose too fast or an agent failed again."));
    const part = (title, items) => {
      if (!items.length) return;
      const d = el("details");
      const ul = el("ul", "lines");
      for (const i of items) ul.append(el("li", "", i));
      d.append(el("summary", "", title), ul);
      c.append(d);
    };
    const open = s.agents.filter((a) => a.state !== "done");
    part("Not finished (" + open.length + ")", open.map((a) => words(a.state) + ": " + a.name + (a.last_failure ? " (" + a.last_failure + ")" : "")));
    part("Latest log lines (" + s.log.length + ")", s.log.map((l) => clock(l.at) + "  " + l.msg));
    box.append(c);
  }
  $("view").replaceChildren(box);
}

function show(page) {
  state.page = page;
  state.run++;
  for (const b of document.querySelectorAll("#tabs button")) b.setAttribute("aria-current", String(b.dataset.page === page));
  for (const id of ["filter", "sort", "stats"]) $(id).hidden = page !== "folders";
  $("wt").parentElement.hidden = page === "watchdog";
  $("projects").hidden = page === "watchdog";
  document.querySelector("main").classList.toggle("wide", page === "watchdog");
  if (state.data) render();
}

async function load() {
  $("info").textContent = "Reading...";
  try {
    state.data = await get("/api/status");
    $("info").textContent = "Registry " + state.data.registry + (state.data.model ? " | sessions on " + state.data.model : "") + " | read " + new Date().toLocaleTimeString();
  } catch (e) {
    $("info").textContent = "Could not read the status: " + e.message;
    return;
  }
  render();
}

const activeKey = (f) => [f.last, f.edited].filter((s) => /^\d{4}-/.test(s)).sort().pop() || "";
const sorters = {
  recent: (a, b) => activeKey(b).localeCompare(activeKey(a)) || a.name.localeCompare(b.name),
  attention: (a, b) => Number(b.stalled) - Number(a.stalled) || (b.dirty || 0) - (a.dirty || 0) || activeKey(b).localeCompare(activeKey(a)),
  name: (a, b) => a.name.localeCompare(b.name),
};

function folders() {
  const out = [];
  for (const p of state.data.projects) {
    if (state.project !== "all" && state.project !== p.key) continue;
    for (const f of shown(p.folders)) out.push(Object.assign({ project: p.name }, f));
  }
  const q = state.q.trim().toLowerCase();
  const kept = q ? out.filter((f) => [f.name, f.branch, f.subject, f.project].join(" ").toLowerCase().includes(q)) : out;
  return kept.sort(sorters[state.sort]);
}

function renderProjects() {
  const nav = $("projects");
  nav.replaceChildren(el("div", "heading", "Projects"));
  const entries = [{ key: "all", name: "All projects", folders: state.data.projects.flatMap((p) => p.folders) }].concat(state.data.projects);
  for (const entry of entries) {
    const p = Object.assign({}, entry, { folders: shown(entry.folders) });
    const dirty = p.folders.filter((f) => f.dirty > 0).length;
    const stalled = p.folders.filter((f) => f.stalled).length;
    const b = el("button", "proj");
    b.type = "button";
    b.setAttribute("aria-current", String(state.project === p.key));
    b.append(el("span", "name", p.name));
    let meta = p.folders.length + " folders, " + dirty + " with uncommitted files";
    if (stalled) meta += ", " + stalled + " stalled";
    b.append(el("span", "meta", meta));
    b.addEventListener("click", () => { state.project = p.key; render(); });
    nav.append(b);
  }
}

function card(f, showProject) {
  const c = el("article", "card" + (f.stalled ? " stalled" : ""));
  const top = el("div", "top");
  top.append(el("span", "folder", f.name));
  if (f.worktree) top.append(el("span", "tag", "worktree"));
  if (showProject) top.append(el("span", "tag", f.project));
  if (f.stalled) top.append(el("span", "tag warn", "stalled"));
  if (f.damaged) top.append(el("span", "tag warn", "notes damaged"));
  if (f.branch === "(missing)") top.append(el("span", "tag warn", "missing"));
  c.append(top);
  const gitless = f.branch === "(no git)" || f.branch === "(missing)";
  c.append(el("div", "subject" + (f.subject ? "" : " muted"), f.subject || (gitless ? "Not a git repository." : "No commits yet.")));
  const meta = el("div", "meta");
  if (!gitless) {
    const b = el("span", "branch", f.branch);
    meta.append(b, document.createTextNode(f.last && f.last !== "none" ? "  |  last commit " + f.last : "  |  no commits"));
    if (f.dirty > 0) {
      let t = "  |  " + f.dirty + " uncommitted";
      if (f.edited) t += ", newest edit " + f.edited + (f.editedDays > 0 ? " (" + f.editedDays + " days ago)" : "");
      meta.append(document.createTextNode(t));
    } else if (f.dirty === 0) {
      meta.append(document.createTextNode("  |  clean"));
    }
  }
  c.append(meta);
  if (f.handoffs.length) c.append(el("div", "meta", "Handoff: " + f.handoffs.join(", ")));
  if (f.notes !== null) c.append(el("div", "meta", f.notes + (f.notes === 1 ? " live note" : " live notes") + " in this folder"));
  return c;
}

function render() {
  if (state.page === "watchdog") { renderWatchdog(); return; }
  renderProjects();
  if (state.page === "check") { state.run++; renderCheck(); return; }
  const list = folders();
  const view = $("view");
  view.replaceChildren();
  const every = state.data.projects.flatMap((p) => p.folders);
  const all = shown(every);
  const hidden = every.length - all.length;
  const dirty = all.filter((f) => f.dirty > 0).length;
  const stalled = all.filter((f) => f.stalled).length;
  $("stats").textContent = all.length + " folders" + (hidden ? " (" + hidden + " worktrees hidden)" : "") + ", " + dirty + " with uncommitted files, " + stalled + " stalled (no edit in " + state.data.stallDays + "+ days)";
  if (!list.length) {
    view.append(el("div", "empty", every.length ? "No folder matches." : "No project folders are listed in " + state.data.registry + ". The README shows what goes in it. Restart this window after making it."));
  } else {
    const grid = el("div", "grid");
    for (const f of list) grid.append(card(f, state.project === "all"));
    view.append(grid);
  }
  const notes = state.data.notes;
  $("notes-head").textContent = "Notes for every project (" + notes.length + ")";
  const ul = $("notes-list");
  ul.replaceChildren();
  for (const n of notes) ul.append(el("li", "", "n" + n.id + " " + n.added + (n.until ? " (until " + n.until + ")" : "") + ": " + n.text));
}

$("q").addEventListener("input", (e) => { state.q = e.target.value; if (state.data) render(); });
$("filter").addEventListener("submit", (e) => e.preventDefault());
$("sort").addEventListener("change", (e) => { state.sort = e.target.value; if (state.data) render(); });
$("wt").addEventListener("change", (e) => { state.worktrees = e.target.checked; if (state.data) render(); });
$("refresh").addEventListener("click", load);
for (const b of document.querySelectorAll("#tabs button")) b.addEventListener("click", () => show(b.dataset.page));
for (const [id, key] of [["pref-theme", "theme"], ["pref-size", "size"]]) $(id).addEventListener("change", (e) => { localStorage.setItem("broadcast." + key, e.target.value); applyPrefs(); });
applyPrefs();
load();
