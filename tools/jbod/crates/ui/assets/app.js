// The window. It reads /api/status every few seconds and draws what it is told: it decides nothing about the drives (the verdict, the order of the findings and the commands come from the suite)
// and it runs nothing. The page is built with createElement and textContent only, so nothing from a drive's name or a finding can become markup.
(function () {
  "use strict";

  var SVGNS = "http://www.w3.org/2000/svg";
  var POLL_MS = 5000;
  // the server reads every 25 s: a picture older than this was not refreshed when it should have been
  var STALE_AFTER_S = 120;

  function $(id) { return document.getElementById(id); }
  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) { n.className = cls; }
    if (text !== undefined && text !== null) { n.textContent = text; }
    return n;
  }
  function clear(n) { while (n.firstChild) { n.removeChild(n.firstChild); } }
  function add(parent) {
    for (var i = 1; i < arguments.length; i++) { if (arguments[i]) { parent.appendChild(arguments[i]); } }
    return parent;
  }
  function plural(n, one, many) { return n + " " + (n === 1 ? one : many); }
  function pct(n) { return Math.round(n) + "%"; }
  function gb(n) { return (n === null || n === undefined) ? "unknown" : Math.round(n).toLocaleString("en-US") + " GB"; }

  var WORD = { OK: "OK", WATCH: "Watch", STALE: "Stale", WARN: "Warn", FAILING: "Failing", ALERT: "Alert", OFFLINE: "Offline", "NOT CONNECTED": "Not connected", UNKNOWN: "Unknown" };
  var FAMILY = { OK: "ok", WATCH: "watch", STALE: "stale", WARN: "warn", FAILING: "failing", ALERT: "alert", OFFLINE: "offline", "NOT CONNECTED": "offline", UNKNOWN: "unknown" };
  var RANK = { ALERT: 0, FAILING: 1, WARN: 2, WATCH: 3, STALE: 4, UNKNOWN: 5, OK: 6 };
  var SEVERITY = { fail: ["failing", "Failing"], alert: ["alert", "Alert"], warn: ["warn", "Warn"], unknown: ["unknown", "Could not tell"], standing: ["watch", "Standing"] };
  var LEVEL = { fail: "Failing", alert: "Alert", warn: "Warn", watch: "Watch", info: "Note" };
  var EFFECT = { "read-only": "read-only", "writes-suite-state": "writes the suite's own files", "silences-reminders": "silences reminders", "changes-drive": "changes a drive", "needs-admin": "needs an admin window", "changes-user-settings": "changes a setting of your Windows account" };

  function icon(family) {
    var svg = document.createElementNS(SVGNS, "svg");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("focusable", "false");
    var use = document.createElementNS(SVGNS, "use");
    use.setAttribute("href", "#i-" + family);
    svg.appendChild(use);
    return svg;
  }
  function badge(family, word) {
    var b = el("span", "badge");
    b.setAttribute("data-st", family);
    add(b, icon(family), el("span", "", word));
    return b;
  }
  function verdictBadge(v) { return badge(FAMILY[v] || "unknown", WORD[v] || v); }

  function duration(sec) {
    if (sec < 90) { return sec + " s"; }
    if (sec < 5400) { return Math.round(sec / 60) + " min"; }
    if (sec < 172800) { return Math.round(sec / 3600) + " h"; }
    return Math.round(sec / 86400) + " d";
  }

  function ageText(hours) {
    if (hours === null || hours === undefined) { return "age unknown"; }
    if (hours < 1) { return "under an hour old"; }
    if (hours < 48) { return Math.round(hours) + " h old"; }
    return Math.round(hours / 24) + " d old";
  }

  // ---------------------------------------------------------------- state and fetching
  var state = { env: null, failed: null, loading: false, rev: -1, version: null, followUp: null };

  function getJson(url) {
    return fetch(url, { headers: { Accept: "application/json" }, cache: "no-store" }).then(function (r) {
      return r.json().then(function (j) {
        if (!r.ok) { throw new Error(j && j.error ? j.error : "HTTP " + r.status); }
        return j;
      });
    });
  }

  function poll(force) {
    if (state.loading) { return; }
    state.loading = true;
    var btn = $("refresh");
    btn.setAttribute("aria-disabled", "true");
    getJson("/api/status" + (force ? "?refresh=1" : "")).then(function (env) {
      state.failed = null;
      if (state.version && env.version !== state.version) { toast("The suite was updated: reload this page."); }
      state.version = env.version;
      state.env = env;
      if (env.refresh === "too-soon") { toast("Not refreshed: the last read was under 5 s ago."); }
      if (env.refresh === "busy") { toast("A read is already running."); }
      if (env.collecting || env.refresh === "started") {
        if (state.followUp) { clearTimeout(state.followUp); }
        state.followUp = setTimeout(function () { state.followUp = null; poll(false); }, 1500);
      }
    }).catch(function (e) {
      state.failed = String(e && e.message ? e.message : e);
    }).then(function () {
      state.loading = false;
      btn.setAttribute("aria-disabled", "false");
      draw();
    });
  }

  var toastTimer = null;
  function toast(text) {
    var t = $("toast");
    t.textContent = text;
    t.hidden = false;
    if (toastTimer) { clearTimeout(toastTimer); }
    toastTimer = setTimeout(function () { t.hidden = true; }, 5000);
  }

  // ---------------------------------------------------------------- patching lists in place (focus stays where it was)
  function patchList(ul, rows, keyOf, build, extraSig) {
    var active = document.activeElement;
    var existing = {};
    Array.prototype.forEach.call(ul.children, function (li) { existing[li.getAttribute("data-key")] = li; });
    var wanted = {};
    rows.forEach(function (row) { wanted[keyOf(row)] = true; });
    // rows that went are removed first, so the rows that stay are not shifted (and blurred) by them
    Object.keys(existing).forEach(function (k) { if (!wanted[k] && existing[k].parentNode === ul) { ul.removeChild(existing[k]); } });
    var prev = null;
    rows.forEach(function (row) {
      var key = keyOf(row);
      var sig = JSON.stringify(row) + (extraSig ? extraSig(row) : "");
      var li = existing[key];
      if (!li || li.getAttribute("data-sig") !== sig) {
        var fresh = build(row);
        fresh.setAttribute("data-key", key);
        fresh.setAttribute("data-sig", sig);
        if (li) {
          var at = active && li.contains(active) ? Array.prototype.indexOf.call(li.querySelectorAll("button"), active) : -1;
          ul.replaceChild(fresh, li);
          if (at >= 0) { var buttons = fresh.querySelectorAll("button"); if (buttons[at]) { active = buttons[at]; } }
        } else {
          ul.appendChild(fresh);
        }
        li = fresh;
      }
      var want = prev ? prev.nextSibling : ul.firstChild;
      if (li !== want) { ul.insertBefore(li, want); }
      prev = li;
    });
    if (active && active !== document.body && document.body.contains(active) && document.activeElement !== active) { active.focus(); }
  }

  // ---------------------------------------------------------------- commands
  function chip(step) {
    var row = el("div", "cmd");
    add(row, el("code", "", step.command));
    var tags = [];
    tags.push(el("span", step.effect === "needs-admin" ? "tag admin" : "tag", EFFECT[step.effect] || step.effect));
    tags.push(el("span", "tag", step.runBy === "user-only" ? "you run it" : "an agent may run it"));
    tags.forEach(function (t) { row.appendChild(t); });
    var b = el("button", "", "Copy");
    b.type = "button";
    b.setAttribute("aria-label", "Copy command: " + step.id);
    b.addEventListener("click", function () { copy(step.command); });
    row.appendChild(b);
    return row;
  }
  function copy(text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(function () { toast("Copied."); }, function () { toast("Could not copy."); });
    } else {
      toast("Could not copy."); // no clipboard access in this browser context
    }
  }

  // ---------------------------------------------------------------- the pieces
  function fleetSentence(s) {
    var items = (s.needsAttention || []).filter(function (i) { return i.severity !== "standing"; });
    var loud = items.filter(function (i) { return i.severity === "fail" || i.severity === "alert" || i.severity === "warn"; });
    var drives = {};
    loud.forEach(function (i) { if (i.driveId) { drives[i.driveId + "|" + i.drive] = true; } });
    var nDrives = Object.keys(drives).length;
    var others = loud.filter(function (i) { return !i.driveId; }).length;
    var unknown = items.filter(function (i) { return i.severity === "unknown"; }).length;
    var names = ["inventory", "live", "events", "guard", "history"];
    var read = names.filter(function (n) { return s.sources[n] && s.sources[n].state === "read"; }).length;
    var cover = read + " of " + names.length + " inputs read";
    var oldest = s.freshness && s.freshness.oldestSmartAgeHours !== null && s.freshness.oldestSmartAgeHours !== undefined ? "; oldest SMART reading " + ageText(s.freshness.oldestSmartAgeHours).replace(" old", "") : "";
    if (s.verdict === "OK") {
      var ok = s.drives.filter(function (d) { return d.connected && d.verdict === "OK"; }).length;
      var held = (s.needsAttention || []).filter(function (i) { return i.severity === "standing"; }).length;
      return "OK: " + plural(ok, "drive", "drives") + " OK" + (held ? ", " + plural(held, "standing condition", "standing conditions") + " listed" : "") + "; " + cover + oldest + ".";
    }
    var parts = [];
    if (nDrives) { parts.push(plural(nDrives, "drive needs", "drives need") + " attention"); }
    if (others) { parts.push(plural(others, "item", "items") + " not tied to one drive"); }
    if (unknown) { parts.push(plural(unknown, "thing", "things") + " could not be checked"); }
    parts.push(cover + oldest);
    return (s.verdict === "ATTENTION" ? "Needs attention: " : "Could not tell: ") + parts.join("; ") + ".";
  }

  function fleetFamily(s) {
    var items = (s.needsAttention || []).filter(function (i) { return i.severity !== "standing"; });
    var has = function (k) { return items.some(function (i) { return i.severity === k; }); };
    if (has("alert")) { return "alert"; }
    if (has("fail")) { return "failing"; }
    if (has("warn")) { return "warn"; }
    if (has("unknown") || s.verdict !== "OK") { return "unknown"; }
    return "ok";
  }

  // Why the picture on the page cannot be taken as the current state of the drives, or null when it can. The words are fixed (no ages in them): the one live line speaks only when its text changes.
  function staleReason(env, failed, nowS) {
    if (failed) { return "this window could not reach the suite"; }
    if (!env || !env.status) { return env && env.error ? "the first read failed" : null; }
    if (env.error) { return "the newest read failed"; }
    var age = pictureAge(env, nowS);
    if (age === null || age > STALE_AFTER_S) { return "the picture has not been refreshed in over " + Math.round(STALE_AFTER_S / 60) + " minutes"; }
    return null;
  }

  function pictureAge(env, nowS) {
    return env && typeof env.generatedAtEpoch === "number" ? Math.max(0, nowS - env.generatedAtEpoch) : null;
  }

  // The one sentence at the top. With a reason to doubt the picture it begins "Could not tell" and repeats what the last picture said; it is never calmer than that picture.
  function fleetLine(env, failed, nowS) {
    var s = env && env.status;
    var why = staleReason(env, failed, nowS);
    if (!s) { return why ? { text: "Could not tell: " + why + ".", family: "unknown" } : { text: "Reading the drives…", family: null }; }
    var sentence = fleetSentence(s);
    var family = fleetFamily(s);
    if (why) { return { text: "Could not tell: " + why + ". The last picture said: " + sentence, family: family === "alert" || family === "failing" || family === "warn" ? family : "unknown" }; }
    return { text: sentence, family: family };
  }

  function setFleet(text, family) {
    var fleet = $("fleet");
    if (fleet.textContent !== text) { fleet.textContent = text; } // the one live line: it speaks only when it changes
    if (family) { fleet.setAttribute("data-st", family); } else { fleet.removeAttribute("data-st"); }
  }

  function drawHeader(env, nowS) {
    var s = env ? env.status : null;
    var age = pictureAge(env, nowS);
    var stamp = s ? "As of " + String(s.generatedAt).replace("T", " ") + " · suite " + env.version + " · data " + (age === null ? "of unknown age" : duration(age) + " old") : "No picture yet";
    if (env && env.error) { stamp += " · the newest read failed"; }
    if (env && env.collecting) { stamp += " · reading…"; }
    if (s && s.lastCheck) { stamp += " · last scheduled check " + ageText(s.lastCheck.ageHours).replace(" old", "") + " ago"; }
    $("stamp").textContent = stamp;
    var line = fleetLine(env, state.failed, nowS);
    setFleet(line.text, line.family);
  }

  function drawBanner(env, s, nowS) {
    var b = $("banner");
    clear(b);
    var lines = [];
    var age = pictureAge(env, nowS);
    if (state.failed) { lines.push("This window could not reach the suite just now (" + state.failed + "). It is showing the last picture it had" + (age === null ? "." : ", " + duration(age) + " old.")); }
    if (env && env.error) { lines.push("The newest read failed (" + env.error + "). It is showing the last good picture" + (age === null ? "." : ", " + duration(age) + " old.")); }
    if (env && s && !state.failed && !env.error && age !== null && age > STALE_AFTER_S) { lines.push("The picture is " + duration(age) + " old: it was not refreshed when it should have been."); }
    problems.forEach(function (p) { lines.push("Part of this page could not be drawn (" + p + ")."); });
    if (s) {
      (s.coverage.notChecked || []).forEach(function (n) { lines.push(n.what + ": " + n.why); });
      var listed = (s.needsAttention || []).some(function (i) { return i.severity !== "standing"; });
      if (s.verdict !== "OK" && !lines.length && !listed && (s.okBlockedBy || []).length) { lines.push("OK is withheld because of: " + s.okBlockedBy.join(", ") + "."); }
    }
    if (!lines.length) { b.hidden = true; return; }
    b.hidden = false;
    b.setAttribute("data-st", state.failed || (env && env.error) || problems.length ? "failing" : "unknown");
    add(b, el("h2", "", "The picture is not complete"));
    var ul = el("ul");
    lines.forEach(function (l) { ul.appendChild(el("li", "", l)); });
    b.appendChild(ul);
  }

  function itemNode(i, steps) {
    var fam = SEVERITY[i.severity] || SEVERITY.warn;
    var li = el("li", "item");
    li.setAttribute("data-st", fam[0]);
    var row = el("div", "row");
    add(row, badge(fam[0], fam[1]), el("span", "who", i.drive || "Not tied to one drive"), el("span", "id", i.id));
    add(li, row, el("p", "", i.text));
    var mine = (i.steps || []).map(function (id) { return steps[id]; }).filter(Boolean);
    if (mine.length) {
      var cmds = el("div", "cmds");
      mine.forEach(function (s) { cmds.appendChild(chip(s)); });
      li.appendChild(cmds);
    } else {
      li.appendChild(el("p", "hint", "No command for this: it is not something a command can change."));
    }
    return li;
  }

  function drawAttention(s) {
    var steps = {};
    (s.nextSteps || []).forEach(function (n) { steps[n.id] = n; });
    var items = (s.needsAttention || []).filter(function (i) { return i.severity !== "standing"; });
    var held = {};
    (s.acknowledged || []).forEach(function (a) { held[a.id] = a; });
    $("attention-hint").textContent = items.length ? plural(items.length, "entry", "entries") + ", worst first. An id such as " + items[0].id + " is what `jbod ack` takes." : "Nothing is listed. That is only a statement when every input was read: see the line at the top.";
    patchList($("items"), items, function (i) { return i.code + "|" + i.driveId + "|" + i.subject; }, function (i) {
      var li = itemNode(i, steps);
      if (held[i.id]) { li.appendChild(el("p", "hint", "Acknowledged until " + held[i.id].until + ": reminders are stopped, the entry stays here.")); }
      return li;
    }, function (i) { return JSON.stringify(held[i.id] || null); });
  }

  function drawHeld(s) {
    var rows = [];
    (s.acknowledged || []).forEach(function (a) { rows.push({ kind: "ack", id: a.id, drive: a.drive, text: a.text, until: a.until, note: a.note }); });
    (s.needsAttention || []).filter(function (i) { return i.severity === "standing"; }).forEach(function (i) { rows.push({ kind: "standing", id: i.id, drive: i.drive, text: i.text }); });
    $("held-section").hidden = rows.length === 0;
    patchList($("held"), rows, function (r) { return r.kind + "|" + r.id + "|" + r.text; }, function (r) {
      var li = el("li", "item");
      li.setAttribute("data-st", r.kind === "ack" ? "unknown" : "watch");
      var row = el("div", "row");
      add(row, badge(r.kind === "ack" ? "unknown" : "watch", r.kind === "ack" ? "Acknowledged" : "Standing"), el("span", "who", r.drive || "Not tied to one drive"), el("span", "id", r.id));
      add(li, row, el("p", "", r.text));
      if (r.kind === "ack") { li.appendChild(el("p", "hint", "Reminders stop until " + r.until + (r.note ? " (" + r.note + ")" : "") + "; the entry still counts in the verdict.")); }
      return li;
    });
  }

  function bitlockerWord(v) { return v === "on" ? "on" : (v === "off" ? "off" : "not known"); }

  function usageBlock(d) {
    var box = el("div", "usage");
    if (d.usedPercent === null || d.usedPercent === undefined) { box.appendChild(el("p", "", "Space used: not known.")); return box; }
    var bar = el("div", "bar");
    bar.setAttribute("aria-hidden", "true");
    var fill = el("i", d.limitPercent && d.usedPercent > d.limitPercent ? "over" : (d.limitPercent && d.usedPercent > d.limitPercent - 5 ? "near" : ""));
    fill.style.width = Math.min(100, d.usedPercent) + "%";
    bar.appendChild(fill);
    if (d.limitPercent) { var tick = el("b"); tick.style.left = Math.min(100, d.limitPercent) + "%"; bar.appendChild(tick); }
    var total = d.sizeGB;
    box.appendChild(bar);
    box.appendChild(el("p", "", pct(d.usedPercent) + " of " + gb(total) + " used, " + gb(d.freeGB) + " free" + (d.limitPercent ? ", guardrail " + pct(d.limitPercent) : "") + "."));
    return box;
  }

  function cardNode(d) {
    var fam = FAMILY[d.verdict] || "unknown";
    var li = el("li");
    var card = el("article", "card");
    card.setAttribute("data-st", fam);
    var title = el("h3", "", d.name);
    title.id = "h-" + d.id.replace(/[^A-Za-z0-9]/g, "_");
    card.setAttribute("aria-labelledby", title.id);
    var head = el("header");
    add(head, title, verdictBadge(d.verdict));
    var bay = d.bay ? "bay " + d.bay + (d.bayConfirmed ? "" : " (unconfirmed)") : "no bay recorded";
    var meta = (d.letters.length ? d.letters.join("/") + ":" : "no letter") + " · " + bay + " · expected " + d.expected + " · " + (d.connectedBasis === "live" ? "read from Windows" : "from the drive inventory only");
    add(card, head, el("p", "meta", meta), usageBlock(d));
    var dl = el("dl", "facts");
    function fact(k, v) { if (v) { add(dl, el("dt", "", k), el("dd", "", v)); } }
    fact("SMART", d.smart.health ? d.smart.health + ", " + ageText(d.smart.ageHours) : "never read");
    fact("Counters", d.smart.summary);
    fact("BitLocker", bitlockerWord(d.bitlocker));
    fact("Model", d.model);
    fact("Role", d.role);
    fact("Serial", d.serial);
    fact("inventory", d.doctorVerdict);
    card.appendChild(dl);
    if (d.findings.length) {
      var ul = el("ul", "finds");
      d.findings.forEach(function (f) {
        var li2 = el("li");
        var lv = el("span", "lv", LEVEL[f.level] || f.level);
        lv.setAttribute("data-st", f.level === "fail" ? "failing" : (f.level === "alert" ? "alert" : (f.level === "warn" ? "warn" : (f.level === "watch" ? "watch" : "unknown"))));
        add(li2, lv, el("span", "", f.text));
        ul.appendChild(li2);
      });
      card.appendChild(ul);
    }
    var actions = el("div", "actions");
    var why = el("button", "", "Why this verdict");
    why.type = "button";
    why.addEventListener("click", function () { openDetail(d, "why", why); });
    var hist = el("button", "", "History");
    hist.type = "button";
    hist.addEventListener("click", function () { openDetail(d, "history", hist); });
    add(actions, why, hist);
    card.appendChild(actions);
    li.appendChild(card);
    return li;
  }

  function drawDrives(s) {
    var connected = s.drives.filter(function (d) { return d.connected; });
    connected.sort(function (a, b) { return (RANK[a.verdict] === undefined ? 5 : RANK[a.verdict]) - (RANK[b.verdict] === undefined ? 5 : RANK[b.verdict]) || a.name.localeCompare(b.name); });
    patchList($("grid"), connected, function (d) { return d.id + "|" + d.name; }, cardNode);
    var away = s.drives.filter(function (d) { return !d.connected; });
    away.sort(function (a, b) { return (RANK[a.verdict] === undefined ? 7 : RANK[a.verdict]) - (RANK[b.verdict] === undefined ? 7 : RANK[b.verdict]) || a.name.localeCompare(b.name); });
    $("away-section").hidden = away.length === 0;
    patchList($("away"), away, function (d) { return d.id + "|" + d.name; }, function (d) {
      var li = el("li");
      li.setAttribute("data-st", FAMILY[d.verdict] || "offline");
      add(li, el("span", "name", d.name), verdictBadge(d.verdict), el("span", "meta", (d.letters.length ? d.letters.join("/") + ":" : "no letter") + " · expected " + d.expected + " · " + (d.smart.date ? "last SMART reading " + String(d.smart.date).replace("T", " ") : "never read")));
      d.findings.filter(function (f) { return f.level !== "info"; }).forEach(function (f) { li.appendChild(el("span", "meta", f.text)); });
      return li;
    });
  }

  function drawProtection(s) {
    var box = $("protection");
    clear(box);
    var p = s.protection;
    if (!p.ok) { add(box, el("p", "", "Copy Guardian was not read: " + p.detail + ". Backup status is unknown.")); return; }
    if (!p.sets.length) { add(box, el("p", "", "Copy Guardian: 0 protected sets registered; nothing is being checked.")); return; }
    var t = el("table");
    var head = el("tr");
    ["Set", "Tier", "Status", "Verified copies", ""].forEach(function (h) { head.appendChild(el("th", "", h)); });
    t.appendChild(el("thead")).appendChild(head);
    var body = el("tbody");
    p.sets.forEach(function (x) {
      var tr = el("tr");
      add(tr, el("td", "", (x.name || "?") + (x.sensitive ? " (sensitive)" : "")), el("td", "", x.tier === null ? "?" : String(x.tier)), el("td", "", x.status || "?"), el("td", "", (x.have === null ? "?" : x.have) + " of " + (x.wanted === null ? "?" : x.wanted)));
      var td = el("td");
      if (x.needsAttention) { td.appendChild(badge("warn", "Below target")); }
      tr.appendChild(td);
      body.appendChild(tr);
    });
    t.appendChild(body);
    box.appendChild(t);
  }

  function drawEvents(s) {
    var box = $("events");
    clear(box);
    if (s.sources.events.state !== "read") { add(box, el("p", "", "The Windows event log was not read (" + s.sources.events.detail + "). Storage trouble in the last " + s.events.sinceHours + " h is unknown.")); return; }
    var keys = Object.keys(s.events.counts).sort();
    if (!keys.length) { add(box, el("p", "", "Windows storage events, last " + s.events.sinceHours + " h: none of the watched types.")); return; }
    var t = el("table");
    var head = el("tr");
    ["Event", "Count", "Newest", ""].forEach(function (h) { head.appendChild(el("th", "", h)); });
    t.appendChild(el("thead")).appendChild(head);
    var body = el("tbody");
    keys.forEach(function (k) {
      var tr = el("tr");
      var quiet = Array.isArray(s.storageTrouble) && s.storageTrouble.indexOf(k) < 0;
      add(tr, el("td", "", k), el("td", "", String(s.events.counts[k])), el("td", "", String((s.events.last || {})[k] || "").replace("T", " ")), el("td", "", quiet ? "listed, not an alert" : ""));
      body.appendChild(tr);
    });
    t.appendChild(body);
    add(box, el("p", "hint", "Last " + s.events.sinceHours + " h."), t);
  }

  // ---------------------------------------------------------------- the drop history
  // What the suite kept of the Windows logs (they are circular): when a dock or a drive dropped out, how far it reached and which drives it named. A history that was not kept or could not be read is
  // shown as unavailable, never as "no drops". The words and the order (flags first, then totals, then the incidents) come from the suite's own `drops` and nothing here decides them.
  var SCOPE = { "whole-enclosure": ["alert", "Whole dock"], "single-drive": ["warn", "One drive"], "several-drives": ["warn", "Several drives"], "unattributed": ["unknown", "No drive resolved"], "host-power": ["unknown", "PC lost power"], "dock-side": ["unknown", "Dock side device, not a drop"], "dock-return": ["unknown", "Dock came back, not a drop"], "power-transition": ["unknown", "Next to a start, sleep or shutdown, not a drop"] };

  function when(t) { return typeof t === "string" ? t.slice(0, 16).replace("T", " ") : ""; }

  // Whether the drop history can be spoken of at all: only a ledger the suite says it kept (or kept but not refreshed lately) can; a missing, unreadable or unrecognised answer is "unavailable",
  // so a status with no drop history, or one this page does not understand, is never drawn as "no drops".
  function dropsKind(d) {
    if (!d || typeof d !== "object") { return "unavailable"; }
    if (d.state === "kept") { return "kept"; }
    if (d.state === "stale") { return "stale"; }
    return "unavailable";
  }

  // The totals line of a kept history. The counts cover the last 14 days, never the whole ledger; a history with a hole (any drop-history-unavailable finding) is never called quiet.
  function dropsTotals(d) {
    var findings = Array.isArray(d.findings) ? d.findings : [];
    var n14 = typeof d.incidents14d === "number" ? d.incidents14d : 0;
    var lesser = typeof d.lesser14d === "number" ? d.lesser14d : 0;
    var holes = findings.some(function (f) { return f && f.code === "drop-history-unavailable"; });
    if (n14 === 0 && lesser === 0) {
      return "No storage incident in the last 14 days" + (holes ? " in the part of the history that could be read: it has holes (listed above)." : ".");
    }
    return "Last 24 h: " + plural(d.incidents24h || 0, "drop", "drops") + "; last 14 days: " + plural(n14, "drop", "drops") + ", " + (d.wholeEnclosure14d || 0) + " of them the whole dock."
      + (lesser ? " Listed and not counted as drops: " + lesser + "." : "");
  }

  function drawDrops(s) {
    var box = $("drops");
    clear(box);
    box.className = "";
    var d = s.drops;
    if (!d || typeof d !== "object") { add(box, el("p", "", "Could not tell: this status carries no drop history."), badge("unknown", "Unavailable")); box.className = "dim"; return; }
    var gone = dropsKind(d) === "unavailable";
    if (gone) {
      box.className = "dim";
      add(box, badge("unknown", "Unavailable"), el("p", "", String(d.detail || "")), el("p", "hint", "Drops cannot be called absent while the history is not kept: `jbod drops` reads the Windows logs now and starts the ledger."));
    } else if (dropsKind(d) === "stale") {
      add(box, badge("stale", "Stale"), el("p", "", String(d.detail || "")));
    } else {
      add(box, el("p", "", String(d.detail || "")));
    }
    (d.channels || []).forEach(function (c) { if (c && c.state === "unavailable") { add(box, el("p", "", "Not readable here: " + c.name + " (" + c.detail + "). What it records is not in the ledger.")); } });
    // flags first
    var findings = Array.isArray(d.findings) ? d.findings : [];
    if (findings.length) {
      var ul = el("ul", "items");
      findings.forEach(function (f) {
        var li = el("li", "item");
        li.setAttribute("data-st", f.code === "drop-history-unavailable" ? "unknown" : "warn");
        add(li, el("p", "", (f.drive ? f.drive + ": " : "") + f.text));
        ul.appendChild(li);
      });
      box.appendChild(ul);
    }
    // then the totals
    if (!gone) { box.appendChild(el("p", "", dropsTotals(d))); }
    // then the incidents
    var inc = Array.isArray(d.incidents) ? d.incidents.slice(0, 12) : [];
    if (inc.length) {
      var t = el("table");
      var head = el("tr");
      ["When", "Reach", "Events", "Drives named"].forEach(function (h) { head.appendChild(el("th", "", h)); });
      t.appendChild(el("thead")).appendChild(head);
      var body = el("tbody");
      inc.forEach(function (i) {
        var tr = el("tr");
        var sc = SCOPE[i.scope] || ["unknown", String(i.scope)];
        var tdScope = el("td");
        tdScope.appendChild(badge(sc[0], sc[1]));
        var counts = Object.keys(i.counts || {}).sort().map(function (k) { return k + " x" + i.counts[k]; }).join(", ");
        var names = (i.drives || []).map(function (a) { return a.name + " (" + a.by + ", " + (a.confirmed ? "confirmed" : "unconfirmed") + ")"; }).join("; ");
        add(tr, el("td", "", when(i.start)), tdScope, el("td", "", counts), el("td", "", names || i.basis));
        body.appendChild(tr);
      });
      t.appendChild(body);
      box.appendChild(t);
      if (Array.isArray(d.incidents) && d.incidents.length > inc.length) { box.appendChild(el("p", "hint", "and " + (d.incidents.length - inc.length) + " older: jbod drops")); }
    }
  }

  function drawSteps(s) {
    var steps = s.nextSteps || [];
    patchList($("steps"), steps, function (n) { return n.id; }, function (n) {
      var li = el("li", "item");
      li.setAttribute("data-st", "watch");
      add(li, el("p", "", n.why + " (addresses " + plural(n.items, "entry", "entries") + ")."), chip(n));
      return li;
    });
    if (!steps.length) { var ul = $("steps"); clear(ul); ul.appendChild(el("li", "hint", "No command is needed for what is listed.")); }
  }

  function drawSources(s) {
    var box = $("sources");
    clear(box);
    var labels = { inventory: "The drive inventory", live: "Windows volume query", events: "Windows event log", guard: "Copy Guardian", history: "history.jsonl" };
    Object.keys(labels).forEach(function (n) {
      var src = s.sources[n];
      if (!src) { return; }
      var row = el("div", "src");
      var fam = src.state === "read" ? "ok" : (src.state === "skipped" ? "offline" : "failing");
      var word = src.state === "read" ? "Read" : (src.state === "skipped" ? "Skipped" : "Not read");
      add(row, el("span", "n", labels[n]), badge(fam, word), el("span", "meta", src.detail + (src.ageHours !== null && src.ageHours !== undefined ? " (" + ageText(src.ageHours) + ")" : "")));
      (src.warnings || []).forEach(function (w) { row.appendChild(el("span", "meta", "Warning: " + w)); });
      box.appendChild(row);
    });
    var last = el("p", "hint");
    last.textContent = s.lastCheck ? "Scheduled check: last ran " + ageText(s.lastCheck.ageHours).replace(" old", "") + " ago; every input last read " + (s.lastCheck.lastOkAgeHours === null ? "never" : ageText(s.lastCheck.lastOkAgeHours).replace(" old", "") + " ago") + "." : "Scheduled check: none yet (jbod watch has not run).";
    box.appendChild(last);
  }

  var problems = [];
  function part(name, fn) {
    try { fn(); } catch (e) { problems.push(name + ": " + (e && e.message ? e.message : String(e))); }
  }

  function draw() {
    var env = state.env;
    var s = env ? env.status : null;
    var nowS = Math.floor(Date.now() / 1000);
    problems = [];
    part("header", function () { drawHeader(env, nowS); });
    if (s) {
      part("what needs a look", function () { drawAttention(s); });
      part("drives", function () { drawDrives(s); });
      part("crew", function () { drawCrew(s); });
      part("acknowledged and standing", function () { drawHeld(s); });
      part("protection", function () { drawProtection(s); });
      part("drop history", function () { drawDrops(s); });
      part("events", function () { drawEvents(s); });
      part("commands", function () { drawSteps(s); });
      part("what was read", function () { drawSources(s); });
    }
    part("notice", function () { drawBanner(env, s, nowS); });
    if (problems.length) { setFleet("Could not tell: part of this page could not be drawn. `jbod status` gives the suite's own answer.", "unknown"); }
  }

  // ---------------------------------------------------------------- the crew
  // Every drive as a rat. The rat itself (role, mood, the fact behind the mood, what to draw) is worked out by the suite (`jbod_core::crew`) and arrives with the status as `crew`, so this page and the 3D meeting
  // show the same rat; the page only draws it. A drive the suite sent no rat for is not drawn as one.
  function crewStr(v) { return typeof v === "string" ? v : ""; }

  // The suite's own next steps for the findings that belong to this drive, once each, in the order the findings are listed. Commands to copy only: the window runs nothing, and nothing here invents a command.
  function crewSteps(s, d) {
    var id = d && typeof d === "object" ? crewStr(d.id) : "";
    if (!id || !s || typeof s !== "object") { return []; }
    var byId = {};
    (Array.isArray(s.nextSteps) ? s.nextSteps : []).forEach(function (n) { if (n && typeof n === "object" && typeof n.id === "string" && crewStr(n.command)) { byId[n.id] = n; } });
    var seen = {};
    var out = [];
    (Array.isArray(s.needsAttention) ? s.needsAttention : []).forEach(function (i) {
      if (!i || typeof i !== "object" || i.driveId !== id || i.severity === "standing") { return; }
      (Array.isArray(i.steps) ? i.steps : []).forEach(function (sid) { if (byId[sid] && !seen[sid]) { seen[sid] = true; out.push(byId[sid]); } });
    });
    return out;
  }

  function svgEl(tag, attrs, cls) {
    var n = document.createElementNS(SVGNS, tag);
    if (cls) { n.setAttribute("class", cls); }
    Object.keys(attrs || {}).forEach(function (k) { n.setAttribute(k, attrs[k]); });
    return n;
  }

  // Drawn in code: shapes only, coloured by classes in style.css (so light, dark and forced colours all apply), decorative (the card's words carry the meaning).
  function ratSvg(rat) {
    var L = rat.look;
    var svg = svgEl("svg", { viewBox: "0 0 120 112", "aria-hidden": "true", focusable: "false" }, "rat coat-" + L.coat + (L.ghost ? " ghost" : "") + " mood-" + rat.mood);
    var body = svgEl("g", {}, "body");
    body.appendChild(svgEl("path", { d: "M88 92c18 0 24-14 18-24", fill: "none" }, "tail"));
    body.appendChild(svgEl("ellipse", { cx: 60, cy: 84, rx: L.belly ? 31 : 24, ry: 22 }, "fur"));
    if (L.suit) { body.appendChild(svgEl("path", { d: L.belly ? "M31 84c0-14 12-24 29-24s29 10 29 24v8c-8 8-50 8-58 0z" : "M36 84c0-12 10-22 24-22s24 10 24 22v8c-6 6-42 6-48 0z" }, "cloth")); }
    if (L.vest) { body.appendChild(svgEl("path", { d: "M44 66l16 8 16-8v26H44z" }, "vest")); }
    if (L.tie) { body.appendChild(svgEl("path", { d: "M60 64l-4 7 4 14 4-14z" }, "accent")); }
    if (L.bag) { var bag = svgEl("g", {}, "bag"); bag.appendChild(svgEl("circle", { cx: 97, cy: 88, r: 11 }, "accent")); var dollar = svgEl("text", { x: 97, y: 93, "text-anchor": "middle" }, "mark"); dollar.textContent = "$"; bag.appendChild(dollar); body.appendChild(bag); }
    body.appendChild(svgEl("circle", { cx: 40, cy: 30, r: 9 }, "fur"));
    body.appendChild(svgEl("circle", { cx: 80, cy: 30, r: 9 }, "fur"));
    body.appendChild(svgEl("circle", { cx: 40, cy: 30, r: 4.5 }, "inner"));
    body.appendChild(svgEl("circle", { cx: 80, cy: 30, r: 4.5 }, "inner"));
    body.appendChild(svgEl("ellipse", { cx: 60, cy: 48, rx: 24, ry: 20 }, "fur"));
    body.appendChild(svgEl("ellipse", { cx: 60, cy: 56, rx: 10, ry: 7 }, "inner"));
    body.appendChild(svgEl("circle", { cx: 60, cy: 52, r: 2.6 }, "nose"));
    ["M36 54l-14-3", "M36 58l-14 3", "M84 54l14-3", "M84 58l14 3"].forEach(function (d) { body.appendChild(svgEl("path", { d: d, fill: "none" }, "whisker")); });
    var eyes = svgEl("g", {}, "eyes");
    [50, 70].forEach(function (cx) {
      if (L.eyes === "closed") { eyes.appendChild(svgEl("path", { d: "M" + (cx - 4) + " 44q4 4 8 0", fill: "none" }, "lid")); }
      else if (L.eyes === "squint") { eyes.appendChild(svgEl("path", { d: "M" + (cx - 4) + " 45h8", fill: "none" }, "lid")); }
      else if (L.eyes === "dots") { eyes.appendChild(svgEl("circle", { cx: cx, cy: 44, r: 1.8 }, "pupil")); }
      else {
        var wide = L.eyes === "wide";
        eyes.appendChild(svgEl("circle", { cx: cx, cy: 44, r: wide ? 6 : 4.5 }, "white"));
        eyes.appendChild(svgEl("circle", { cx: cx + (L.eyes === "side" ? 2 : 0), cy: 44, r: wide ? 2 : 2.4 }, "pupil"));
      }
    });
    body.appendChild(eyes);
    var mouth = { smile: "M54 62q6 4 12 0", flat: "M54 63h12", wobble: "M53 63q3-3 6 0t6 0t2 0", open: "M56 62q4 7 8 0z" }[L.mouth] || "M54 63h12";
    body.appendChild(svgEl("path", { d: mouth, fill: L.mouth === "open" ? "currentColor" : "none" }, "mouth"));
    if (L.hat === "fedora") { body.appendChild(svgEl("ellipse", { cx: 60, cy: 32, rx: 31, ry: 5 }, "hat")); body.appendChild(svgEl("path", { d: "M44 32c0-16 6-20 16-20s16 4 16 20z" }, "hat")); body.appendChild(svgEl("path", { d: "M44 28h32", fill: "none" }, "band")); }
    if (L.hat === "cap") { body.appendChild(svgEl("path", { d: "M40 34c0-14 10-20 20-20s20 6 20 20z" }, "hat")); body.appendChild(svgEl("path", { d: "M78 34h16", fill: "none" }, "band")); }
    if (L.hat === "nightcap") { body.appendChild(svgEl("path", { d: "M40 34c2-14 12-22 30-20l16 8-10 4c0 4-4 8-8 8z" }, "hat")); body.appendChild(svgEl("circle", { cx: 86, cy: 22, r: 4 }, "accent")); }
    if (L.sweat) { body.appendChild(svgEl("path", { d: "M90 36q-5 8 0 10q5-2 0-10z" }, "drop")); }
    svg.appendChild(body);
    if (L.zz) { var z = svgEl("text", { x: 96, y: 22 }, "mark z"); z.textContent = "z z"; svg.appendChild(z); }
    if (L.question) { var q = svgEl("text", { x: 100, y: 22 }, "mark q"); q.textContent = "?"; svg.appendChild(q); }
    return svg;
  }

  function crewCard(row) {
    var d = row.d;
    var rat = row.rat;
    var li = el("li");
    var card = el("article", "card crew-card");
    card.setAttribute("data-st", rat.family);
    var title = el("h3", "", rat.nickname);
    title.id = "c-" + String(d.id).replace(/[^A-Za-z0-9]/g, "_");
    card.setAttribute("aria-labelledby", title.id);
    var head = el("header");
    add(head, title, verdictBadge(d.verdict));
    var stage = el("div", "stage");
    stage.appendChild(ratSvg(rat));
    var who = el("p", "crew-role");
    add(who, el("strong", "", rat.roleWord), document.createTextNode(" · " + rat.moodWord));
    var meta = (d.letters.length ? d.letters.join("/") + ":" : "no letter") + " · " + d.name + " · " + (d.sizeGB ? gb(d.sizeGB) : "size not known");
    add(card, head, stage, who, el("p", "story", rat.story), el("p", "because", "Why: " + rat.why), el("p", "meta", rat.nameWhy), el("p", "meta", rat.clanWhy), el("p", "meta", meta));
    if (d.connected) { card.appendChild(usageBlock(d)); }
    if (d.connected) { card.appendChild(el("p", "meta", rat.vestText)); }
    if (row.cmds.length) {
      var cmds = el("div", "cmds");
      cmds.appendChild(el("p", "hint", "Commands for what is listed on this drive. They are text to copy: this window runs nothing."));
      row.cmds.forEach(function (c) { cmds.appendChild(chip(c)); });
      card.appendChild(cmds);
    }
    var actions = el("div", "actions");
    var why = el("button", "", "Why this verdict");
    why.type = "button";
    why.setAttribute("aria-label", "Why this verdict: " + d.name);
    why.addEventListener("click", function () { openDetail(d, "why", why); });
    var hist = el("button", "", "History");
    hist.type = "button";
    hist.setAttribute("aria-label", "History: " + d.name);
    hist.addEventListener("click", function () { openDetail(d, "history", hist); });
    add(actions, why, hist);
    card.appendChild(actions);
    li.appendChild(card);
    return li;
  }

  function drawCrew(s) {
    var byId = {};
    (Array.isArray(s.crew) ? s.crew : []).forEach(function (r) { if (r && typeof r.id === "string") { byId[r.id] = r; } });
    var rows = s.drives.filter(function (d) { return byId[d.id]; }).map(function (d) { return { d: d, rat: byId[d.id], cmds: crewSteps(s, d) }; });
    function order(a, b) { return (RANK[a.d.verdict] === undefined ? 7 : RANK[a.d.verdict]) - (RANK[b.d.verdict] === undefined ? 7 : RANK[b.d.verdict]) || a.d.name.localeCompare(b.d.name); }
    var here = rows.filter(function (r) { return r.d.connected; }).sort(order);
    var gone = rows.filter(function (r) { return !r.d.connected; }).sort(order);
    $("crew-hint").textContent = plural(here.length, "drive", "drives") + " connected" + (gone.length ? ", " + gone.length + " not" : "") + ". The look follows the drive's real state; the facts and the reason for the mood are on each card.";
    function key(r) { return r.d.id + "|" + r.d.name; }
    patchList($("crew"), here, key, crewCard);
    $("crew-away-section").hidden = gone.length === 0;
    patchList($("crew-away"), gone, key, crewCard);
  }

  // ---------------------------------------------------------------- the detail dialog
  var detail ={ drive: null, opener: null, openerKey: null, openerIndex: 0, tab: "why", seq: 0 };

  function ruleNode(r) {
    var row = el("div", "rule");
    var fam = r.state === "fired" ? ({ fail: "failing", alert: "alert", warn: "warn", watch: "watch" }[r.level] || "unknown") : (r.state === "not-run" ? "unknown" : "ok");
    row.setAttribute("data-st", fam);
    add(row, el("span", "state", r.state === "fired" ? "Fired" : (r.state === "not-run" ? "Not run" : "Passed")));
    var right = el("div");
    add(right, el("div", "what", r.title));
    if (r.state === "not-run") { right.appendChild(el("div", "why", r.reason || "")); }
    else { right.appendChild(el("div", "why", r.measured + " · compared with " + r.comparedWith + " · " + r.source)); }
    row.appendChild(right);
    return row;
  }

  function showWhy(e, d) {
    var body = $("detail-body");
    clear(body);
    add(body, el("p", "", e.verdict + ": " + e.passed + " passed, " + e.fired + " fired, " + e.notRun + " not run."));
    if (d && String(d.verdict).toUpperCase() !== String(e.verdict).toUpperCase()) {
      add(body, el("p", "hint", "The card says " + d.verdict + ": it was drawn from an earlier read. This answer was worked out from a fresh read."));
    }
    var order = { fired: 0, "not-run": 1, passed: 2 };
    var rules = e.rules.slice().sort(function (a, b) { return order[a.state] - order[b.state]; });
    var notRun = rules.filter(function (r) { return r.state === "not-run"; });
    rules.filter(function (r) { return r.state !== "not-run"; }).forEach(function (r) { body.appendChild(ruleNode(r)); });
    if (notRun.length) {
      var more = el("details", "notrun");
      more.appendChild(el("summary", "", plural(notRun.length, "rule", "rules") + " not run"));
      notRun.forEach(function (r) { more.appendChild(ruleNode(r)); });
      body.appendChild(more);
    }
    var rd = e.reading;
    add(body, el("h3", "", "The reading"));
    add(body, el("p", "", "Now: " + (rd.now ? String(rd.now).replace("T", " ") + " · " + rd.nowSummary : "none")));
    add(body, el("p", "", "Previous: " + (rd.previousSummary ? rd.previous + " · " + rd.previousSummary : "none")));
    rd.baseline.forEach(function (b) { body.appendChild(el("p", "", "Compared with: " + b.counter.replace(/_/g, " ") + " " + b.value + " on " + (b.since || "an undated reading"))); });
    var c = e.config;
    add(body, el("h3", "", "The settings that applied"));
    add(body, el("p", "", "Expected " + c.expected + " (" + c.expectedFrom + "); guardrail " + (c.limitPercent === null ? "none" : pct(c.limitPercent)) + " (" + c.limitFrom + "); bay " + (c.bay === null ? "none" : c.bay + (c.bayConfirmed ? "" : " (not confirmed)")) + "."));
    if (e.reference.length) {
      add(body, el("h3", "", "What the counters count"));
      e.reference.forEach(function (p) { body.appendChild(el("p", "", p[0] + ": " + p[1])); });
    }
  }

  function showHistory(h) {
    var body = $("detail-body");
    clear(body);
    if (!h.readings.length) { add(body, el("p", "", "No readings are recorded yet. `jbod record`, or the scheduled check, writes them.")); return; }
    add(body, el("p", "", plural(h.readings.length, "reading", "readings") + " from " + h.first + " to " + h.last + (h.spanDays !== null ? ", spanning " + Math.round(h.spanDays) + " d" : "") + ". Nothing is smoothed and no gap is filled in."));
    var t = el("table");
    var head = el("tr");
    ["Read", "Power-on hours", "Health", "Counters", "Used"].forEach(function (x) { head.appendChild(el("th", "", x)); });
    t.appendChild(el("thead")).appendChild(head);
    var tb = el("tbody");
    h.readings.forEach(function (r) {
      var tr = el("tr");
      add(tr, el("td", "", r.smartDate), el("td", "", r.hours === null ? "-" : r.hours.toLocaleString("en-US") + " h"), el("td", "", r.health || "-"), el("td", "", r.counters), el("td", "", r.usedGB === null ? "" : Math.round(r.usedGB) + " GB"));
      tb.appendChild(tr);
    });
    t.appendChild(tb);
    body.appendChild(t);
  }

  function selectTab(tab) {
    detail.tab = tab;
    $("tab-why").setAttribute("aria-selected", tab === "why" ? "true" : "false");
    $("tab-history").setAttribute("aria-selected", tab === "history" ? "true" : "false");
    $("tab-why").setAttribute("tabindex", tab === "why" ? "0" : "-1");
    $("tab-history").setAttribute("tabindex", tab === "history" ? "0" : "-1");
    var body = $("detail-body");
    clear(body);
    body.appendChild(el("p", "hint", "Reading…"));
    var d = detail.drive;
    var seq = ++detail.seq; // an answer that comes back after another drive or tab was asked for is dropped
    var key = d.id || (d.letters.length ? d.letters[0] : (d.serial || d.name));
    getJson("/api/" + (tab === "why" ? "explain" : "history") + "?drive=" + encodeURIComponent(key)).then(function (j) {
      if (seq !== detail.seq) { return; }
      if (tab === "why") { showWhy(j, d); } else { showHistory(j); }
    }).catch(function (e) {
      if (seq !== detail.seq) { return; }
      clear(body);
      body.appendChild(el("p", "", "Could not read this: " + (e && e.message ? e.message : e)));
    });
  }

  function openDetail(d, tab, opener) {
    detail.drive = d;
    detail.opener = opener;
    detail.openerKey = d.id + "|" + d.name;
    detail.openerIndex = tab === "why" ? 0 : 1;
    $("detail-title").textContent = d.name;
    var dlg = $("detail");
    if (!dlg.open) { dlg.showModal(); }
    selectTab(tab);
  }

  // Focus goes back to the button that opened the dialog; the card may have been redrawn since, so it is found again by its key.
  function refocusOpener() {
    if (detail.opener && document.body.contains(detail.opener)) { detail.opener.focus(); return; }
    var lists = [$("grid"), $("crew")];
    for (var l = 0; l < lists.length; l++) {
      var cards = lists[l].children;
      for (var i = 0; i < cards.length; i++) {
        if (cards[i].getAttribute("data-key") === detail.openerKey && !cards[i].closest("[hidden]")) {
          var buttons = cards[i].querySelectorAll("button");
          var b = buttons[detail.openerIndex] || buttons[0];
          if (b) { b.focus(); return; }
        }
      }
    }
    $(view.current === "crew" ? "view-tab-crew" : "drives").focus();
  }

  function closeDetail() {
    var dlg = $("detail");
    if (dlg.open) { dlg.close(); }
    refocusOpener();
  }

  // ---------------------------------------------------------------- the two views
  // The page has two views of the same picture: the overview, and the crew. Only the one selected is shown (the other is hidden, so keyboard and controller skip it).
  var view = { current: "overview" };
  var VIEWS = ["overview", "crew"];

  function selectView(v) {
    if (VIEWS.indexOf(v) < 0) { v = "overview"; }
    view.current = v;
    VIEWS.forEach(function (n) {
      $("view-tab-" + n).setAttribute("aria-selected", n === v ? "true" : "false");
      $("view-tab-" + n).setAttribute("tabindex", n === v ? "0" : "-1");
      $("view-" + n).hidden = n !== v;
    });
    setting("jbod-view", v);
  }

  // ---------------------------------------------------------------- the suite's own checks
  function runDoctor() {
    var box = $("doctor");
    clear(box);
    box.appendChild(el("p", "hint", "Running the checks…"));
    getJson("/api/doctor").then(function (checks) {
      clear(box);
      var t = el("table");
      var head = el("tr");
      ["Check", "State", "Detail"].forEach(function (x) { head.appendChild(el("th", "", x)); });
      t.appendChild(el("thead")).appendChild(head);
      var tb = el("tbody");
      var fam = { ok: "ok", warn: "warn", unknown: "unknown", fail: "failing" };
      var word = { ok: "OK", warn: "Warn", unknown: "Could not tell", fail: "Fail" };
      checks.forEach(function (c) {
        var tr = el("tr");
        var td = el("td");
        td.appendChild(badge(fam[c.state] || "unknown", word[c.state] || c.state));
        add(tr, el("td", "", c.name), td, el("td", "", c.detail));
        tb.appendChild(tr);
      });
      t.appendChild(tb);
      box.appendChild(t);
    }).catch(function (e) {
      clear(box);
      box.appendChild(el("p", "", "The checks could not be run: " + (e && e.message ? e.message : e)));
    });
  }

  // ---------------------------------------------------------------- controller
  // Nothing here runs unless a controller is plugged in and pressed. D-pad or left stick: move to the nearest thing in that direction. A: press what is focused. B: close the dialog.
  // Y: refresh. LB / RB: the dialog's tabs. Right stick: scroll. Every press only moves focus, scrolls or presses a button of this page, and none of those runs anything on the machine.
  var FOCUSABLE = 'button, a[href], summary, [tabindex]:not([tabindex="-1"])';
  var PAD_FIRST_MS = 380;
  var PAD_NEXT_MS = 140;
  var PAD_DEADZONE = 0.55;

  // rects are {x, y, w, h}; the index of the nearest one in a direction ("up" "down" "left" "right") from `from`, or -1. Something that overlaps the current one across the direction of travel counts as nearer.
  function padStep(rects, from, dir) {
    if (!rects.length || from < 0 || from >= rects.length) { return -1; }
    var c = rects[from];
    var cx = c.x + c.w / 2;
    var cy = c.y + c.h / 2;
    var horiz = dir === "left" || dir === "right";
    var best = -1;
    var bestScore = Infinity;
    rects.forEach(function (r, i) {
      if (i === from) { return; }
      var dx = r.x + r.w / 2 - cx;
      var dy = r.y + r.h / 2 - cy;
      var along = dir === "right" ? dx : (dir === "left" ? -dx : (dir === "down" ? dy : -dy));
      if (along <= 1) { return; }
      var across = horiz ? Math.abs(dy) : Math.abs(dx);
      var overlap = horiz ? Math.min(c.y + c.h, r.y + r.h) - Math.max(c.y, r.y) : Math.min(c.x + c.w, r.x + r.w) - Math.max(c.x, r.x);
      var score = along + across * (overlap > 0 ? 1 : 4);
      if (score < bestScore) { bestScore = score; best = i; }
    });
    return best;
  }

  // Where the controller starts when nothing is focused: the thing nearest the vertical middle of what is showing, the leftmost on a tie; things on screen before things off it.
  function padStart(rects, viewTop, viewBottom) {
    var mid = (viewTop + viewBottom) / 2;
    var best = -1;
    var bestDist = Infinity;
    rects.forEach(function (r, i) {
      var dist = Math.abs(r.y + r.h / 2 - mid) + (r.y + r.h > viewTop && r.y < viewBottom ? 0 : 1e6);
      if (dist < bestDist - 1 || (Math.abs(dist - bestDist) <= 1 && best >= 0 && r.x < rects[best].x)) { bestDist = dist; best = i; }
    });
    return best;
  }

  function padUsable(n) {
    if (n.classList.contains("skip") || n.closest("[hidden], [inert]")) { return false; }
    var r = n.getBoundingClientRect();
    return r.width >= 2 && r.height >= 2 && getComputedStyle(n).visibility !== "hidden";
  }

  function padCandidates() {
    var dlg = $("detail");
    var root = dlg.open ? dlg : document;
    return Array.prototype.filter.call(root.querySelectorAll(FOCUSABLE), padUsable);
  }

  function padRects(list) {
    return list.map(function (n) { var r = n.getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; });
  }

  function padShow() { document.documentElement.setAttribute("data-pad", "on"); }
  function padHide() { document.documentElement.removeAttribute("data-pad"); }

  function padMove(dir) {
    var list = padCandidates();
    if (!list.length) { return; }
    var rects = padRects(list);
    var from = list.indexOf(document.activeElement);
    var to = from < 0 ? padStart(rects, 0, window.innerHeight) : padStep(rects, from, dir);
    if (to < 0) { return; }
    list[to].focus({ preventScroll: true });
    list[to].scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
  }

  function padScroll(amount) {
    var dlg = $("detail");
    var target = dlg.open ? $("detail-body") : null;
    if (target) { target.scrollTop += amount; } else { window.scrollBy(0, amount); }
  }

  var padPrev = {};
  var padHeld = { dir: null, since: 0, last: 0 };

  function padEdge(p, i) {
    var on = !!(p.buttons[i] && p.buttons[i].pressed);
    var was = !!padPrev[i];
    padPrev[i] = on;
    return on && !was;
  }

  function padRead(p, now) {
    var dir = null;
    if (p.buttons[12] && p.buttons[12].pressed) { dir = "up"; }
    else if (p.buttons[13] && p.buttons[13].pressed) { dir = "down"; }
    else if (p.buttons[14] && p.buttons[14].pressed) { dir = "left"; }
    else if (p.buttons[15] && p.buttons[15].pressed) { dir = "right"; }
    else {
      var x = p.axes[0] || 0;
      var y = p.axes[1] || 0;
      if (Math.max(Math.abs(x), Math.abs(y)) > PAD_DEADZONE) { dir = Math.abs(x) > Math.abs(y) ? (x > 0 ? "right" : "left") : (y > 0 ? "down" : "up"); }
    }
    if (!dir) { padHeld.dir = null; }
    else if (dir !== padHeld.dir) { padHeld = { dir: dir, since: now, last: now }; padShow(); padMove(dir); }
    else if (now - padHeld.since > PAD_FIRST_MS && now - padHeld.last > PAD_NEXT_MS) { padHeld.last = now; padMove(dir); }

    var ry = p.axes[3] || 0;
    if (Math.abs(ry) > PAD_DEADZONE) { padShow(); padScroll(ry * 22); }

    if (padEdge(p, 0)) {
      padShow();
      var a = document.activeElement;
      if (a && a !== document.body && padCandidates().indexOf(a) >= 0) { a.click(); } else { padMove("down"); }
    }
    if (padEdge(p, 1)) { padShow(); if ($("detail").open) { closeDetail(); } }
    if (padEdge(p, 3)) { padShow(); if (!$("detail").open && $("refresh").getAttribute("aria-disabled") !== "true") { poll(true); } }
    var left = padEdge(p, 4);
    var right = padEdge(p, 5);
    if ((left || right) && $("detail").open && detail.drive) { padShow(); selectTab(left ? "why" : "history"); }
    else if (left || right) { padShow(); selectView(left ? "overview" : "crew"); }
  }

  // a timer rather than animation frames: a frame is not delivered to a page that is not on screen, and a controller should still answer
  var PAD_TICK_MS = 16;
  var padFrame = null;
  function padLoop() {
    var now = performance.now();
    var pads = navigator.getGamepads ? navigator.getGamepads() : [];
    var p = null;
    for (var i = 0; i < pads.length; i++) { if (pads[i] && pads[i].connected) { p = pads[i]; break; } }
    if (!p) { padFrame = null; return; }
    try { padRead(p, now); } catch (e) { /* one bad frame must not end the controller */ }
    padFrame = setTimeout(padLoop, PAD_TICK_MS);
  }
  function padBegin() {
    if (padFrame) { clearTimeout(padFrame); }
    padFrame = setTimeout(padLoop, PAD_TICK_MS);
  }

  // ---------------------------------------------------------------- display settings
  function setting(name, value) { try { if (value === undefined) { return localStorage.getItem(name); } localStorage.setItem(name, value); } catch (e) { /* storage may be blocked: the page works without it */ } return null; }

  function applyDensity(v) {
    document.documentElement.setAttribute("data-density", v);
    Array.prototype.forEach.call(document.querySelectorAll("[data-density]"), function (b) { if (b.tagName === "BUTTON") { b.setAttribute("aria-pressed", b.getAttribute("data-density") === v ? "true" : "false"); } });
  }
  function applyTheme(v) {
    if (v === "system") { document.documentElement.removeAttribute("data-theme"); } else { document.documentElement.setAttribute("data-theme", v); }
    Array.prototype.forEach.call(document.querySelectorAll("[data-theme-set]"), function (b) { b.setAttribute("aria-pressed", b.getAttribute("data-theme-set") === v ? "true" : "false"); });
  }

  function start() {
    applyDensity(setting("jbod-density") || "comfortable");
    applyTheme(setting("jbod-theme") || "system");
    Array.prototype.forEach.call(document.querySelectorAll("button[data-density]"), function (b) {
      b.addEventListener("click", function () { var v = b.getAttribute("data-density"); setting("jbod-density", v); applyDensity(v); });
    });
    Array.prototype.forEach.call(document.querySelectorAll("button[data-theme-set]"), function (b) {
      b.addEventListener("click", function () { var v = b.getAttribute("data-theme-set"); setting("jbod-theme", v); applyTheme(v); });
    });
    $("refresh").addEventListener("click", function () { if ($("refresh").getAttribute("aria-disabled") !== "true") { poll(true); } });
    $("run-doctor").addEventListener("click", runDoctor);
    $("detail-close").addEventListener("click", closeDetail);
    $("detail").addEventListener("cancel", function () { setTimeout(refocusOpener, 0); });
    $("tab-why").addEventListener("click", function () { selectTab("why"); });
    $("tab-history").addEventListener("click", function () { selectTab("history"); });
    // the tab pattern: arrows (and Home / End) move between the tabs and open the one reached; only the selected tab is in the Tab order
    $("detail").querySelector('[role="tablist"]').addEventListener("keydown", function (e) {
      var to = null;
      if (e.key === "ArrowLeft" || e.key === "ArrowUp" || e.key === "Home") { to = "why"; }
      if (e.key === "ArrowRight" || e.key === "ArrowDown" || e.key === "End") { to = "history"; }
      if (!to) { return; }
      e.preventDefault();
      selectTab(to);
      $("tab-" + to).focus();
    });
    selectView(setting("jbod-view") || "overview");
    VIEWS.forEach(function (n) { $("view-tab-" + n).addEventListener("click", function () { selectView(n); }); });
    $("view-tabs").addEventListener("keydown", function (e) {
      var at = VIEWS.indexOf(view.current);
      var to = null;
      if (e.key === "ArrowLeft" || e.key === "ArrowUp") { to = VIEWS[(at + VIEWS.length - 1) % VIEWS.length]; }
      if (e.key === "ArrowRight" || e.key === "ArrowDown") { to = VIEWS[(at + 1) % VIEWS.length]; }
      if (e.key === "Home") { to = VIEWS[0]; }
      if (e.key === "End") { to = VIEWS[VIEWS.length - 1]; }
      if (!to) { return; }
      e.preventDefault();
      selectView(to);
      $("view-tab-" + to).focus();
    });
    // the skip links point into the overview
    Array.prototype.forEach.call(document.querySelectorAll("a.skip"), function (a) { a.addEventListener("click", function () { selectView("overview"); }); });
    window.addEventListener("gamepadconnected", padBegin);
    ["mousedown", "keydown", "touchstart"].forEach(function (t) { document.addEventListener(t, padHide, true); });
    if (navigator.getGamepads && Array.prototype.some.call(navigator.getGamepads(), function (g) { return g && g.connected; })) { padBegin(); }
    document.addEventListener("keydown", function (e) {
      if (e.altKey && (e.key === "r" || e.key === "R")) { e.preventDefault(); if ($("refresh").getAttribute("aria-disabled") !== "true") { poll(true); } }
    });
    document.addEventListener("visibilitychange", function () { if (!document.hidden) { poll(false); if (padFrame) { padBegin(); } } });
    poll(false);
    setInterval(function () { if (!document.hidden) { poll(false); } }, POLL_MS);
  }

  if (typeof document !== "undefined") { start(); }
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { fleetSentence: fleetSentence, fleetFamily: fleetFamily, fleetLine: fleetLine, staleReason: staleReason, duration: duration, padStep: padStep, padStart: padStart, crewSteps: crewSteps, dropsKind: dropsKind, dropsTotals: dropsTotals, STALE_AFTER_S: STALE_AFTER_S };
  }
})();
