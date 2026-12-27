"use strict";
// The window's page. It reads /api/library and draws it with textContent only: nothing from the library is ever parsed as markup.
(function () {
  var POLL_MS = 30000;
  var TIMEOUT_MS = 20000;
  var CHUNK = 200;
  var SORTS = ["shelf", "size", "name", "added", "look"];
  var SIZES = ["normal", "large", "xlarge"];

  var L = window.Logic;
  var STATES = L.STATES;
  var num = L.num, human = L.human, plural = L.plural, age = L.age, needsLook = L.needsLook, fromName = L.fromName, zimName = L.zimName;

  var state = {
    data: null, error: null, lastError: "", sig: "", seq: 0, debounce: null, timer: null,
    q: "", shelf: "", st: "", basis: "", sort: "shelf", limit: CHUNK, keys: true, size: "normal", theme: "", open: {}
  };

  var $ = function (id) { return document.getElementById(id); };

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined && text !== null) node.textContent = text;
    return node;
  }

  function pill(kind, text) { return el("span", "pill " + kind, text); }

  // Text with the search words marked, built from text nodes and <mark> elements only (the spans come from Logic.markSpans).
  function marked(parent, text) {
    var pos = 0;
    L.markSpans(text, state.q).forEach(function (span) {
      if (span[0] > pos) parent.appendChild(document.createTextNode(text.slice(pos, span[0])));
      parent.appendChild(el("mark", "", text.slice(span[0], span[1])));
      pos = span[1];
    });
    if (pos < text.length) parent.appendChild(document.createTextNode(text.slice(pos)));
    return parent;
  }

  function copyButton(text, label) {
    var btn = el("button", "", label || "Copy command");
    btn.type = "button";
    var done = el("span", "copied");
    done.setAttribute("role", "status");
    btn.addEventListener("click", function () {
      var ok = function () { done.textContent = "Copied."; };
      var fail = function () { done.textContent = "Select the command and press Ctrl+C."; };
      if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(text).then(ok, fail);
      else fail();
    });
    var box = el("span", "copy");
    box.appendChild(btn);
    box.appendChild(done);
    return box;
  }

  // ---- header, banner, stamp ----

  function renderStamp() {
    var s = $("stamp");
    if (state.data) {
      var seconds = Math.max(0, Math.round(Date.now() / 1000 - state.data.generatedAtEpoch));
      s.textContent = state.error
        ? "The latest read failed. Showing the read from " + age(seconds) + "."
        : "Read " + age(seconds) + ". Sizes only; bytes are not re-read here.";
    } else {
      s.textContent = state.error ? "Nothing read yet." : "Reading the library…";
    }
  }

  function renderBanner() {
    var b = $("banner");
    if (state.error) {
      b.hidden = false;
      b.textContent = state.error + (state.data ? " The picture below is the last good read." : "");
      // announced once per new message, not on every poll
      b.setAttribute("role", state.error !== state.lastError ? "alert" : "status");
      state.lastError = state.error;
    } else {
      b.hidden = true;
      b.textContent = "";
      state.lastError = "";
    }
    var stale = !!state.error && !!state.data;
    $("main").classList.toggle("stale", stale);
    document.body.classList.toggle("stale", stale);
    document.title = state.error ? "Offline library: read failed" : state.data ? "Offline library (" + plural(state.data.totals.items, "item", "items") + ")" : "Offline library";
  }

  function renderChip(d) {
    var chip = $("chip");
    chip.hidden = false;
    chip.textContent = d.kiwix.listening ? "Reader port: answering" : "Reader: not running";
    chip.className = "chip " + (d.kiwix.listening ? "on" : "off");
  }

  // ---- flagged ----

  function applyFilter(which, value) {
    state.shelf = "";
    state.st = "";
    state.basis = "";
    state.q = "";
    $("q").value = "";
    state[which] = value;
    state.limit = CHUNK;
    syncUrl();
    load(false, function () { $("h-items").focus(); });
  }

  function flag(kind, tag, text, which, value) {
    var li = el("li", kind);
    li.appendChild(el("span", "tag", tag));
    li.appendChild(el("span", "", text));
    if (which) {
      var btn = el("button", "", "Show");
      btn.type = "button";
      btn.setAttribute("aria-label", "Show " + tag.toLowerCase());
      btn.addEventListener("click", function () { applyFilter(which, value); });
      li.appendChild(btn);
    }
    return li;
  }

  function renderFlags(d) {
    var list = $("flags");
    list.textContent = "";
    L.flagsFor(d).forEach(function (f) { list.appendChild(flag(f.kind, f.tag, f.text, f.which, f.value)); });
    $("attention-section").hidden = list.children.length === 0;
  }

  // ---- reader ----

  function renderRead(d) {
    $("read-section").hidden = false;
    var box = $("read");
    box.textContent = "";
    var k = d.kiwix;
    var line = el("p");
    if (k.listening) {
      line.appendChild(pill("ok", "Answering"));
      line.appendChild(document.createTextNode(" Something is answering on 127.0.0.1:" + k.port + ", the port the reader uses. This window cannot tell whether it is Kiwix. "));
      var a = el("a", "", "Open it");
      a.href = k.url;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      line.appendChild(a);
      box.appendChild(line);
      box.appendChild(el("p", "hint", "Each ZIM below has an Open link to its front page; it works when that is Kiwix serving this library."));
    } else {
      line.appendChild(pill("plain", "Not running"));
      line.appendChild(document.createTextNode(d.totals.zims
        ? " The reader (Kiwix) is not answering on 127.0.0.1:" + k.port + ". Command to start it from a terminal:"
        : " The manifest lists no ZIM file to serve."));
      box.appendChild(line);
      if (d.totals.zims) {
        var cmd = el("code", "cmd", k.command);
        box.appendChild(cmd);
        box.appendChild(copyButton(k.command));
        if (!k.programFound) box.appendChild(el("p", "hint", "kiwix-serve is not unpacked in the library; that command prints how."));
      }
    }
  }

  // ---- doors (shelves), filters ----

  function renderDoors(d) {
    var box = $("doors");
    var active = document.activeElement;
    var had = active && active.classList && active.classList.contains("door") ? active.getAttribute("data-value") : null;
    box.textContent = "";
    var all = el("button", "door", "");
    all.type = "button";
    all.setAttribute("data-value", "");
    all.setAttribute("aria-pressed", state.shelf === "" ? "true" : "false");
    all.appendChild(el("span", "door-name", "All shelves"));
    all.appendChild(el("span", "door-meta", num(d.total) + " " + (d.total === 1 ? "item" : "items")));
    all.addEventListener("click", function () { setShelf(""); });
    box.appendChild(all);
    d.facets.shelf.forEach(function (f) {
      var info = d.shelves.filter(function (s) { return s.shelf === f.value; })[0];
      var b = el("button", "door", "");
      b.type = "button";
      b.setAttribute("data-value", f.value);
      b.setAttribute("aria-pressed", state.shelf === f.value ? "true" : "false");
      b.appendChild(el("span", "door-name", L.shelfInfo(d, f.value).title));
      b.appendChild(el("span", "door-meta", plural(f.count, "item", "items") + (info ? " · " + human(info.bytes) : "")));
      b.addEventListener("click", function () { setShelf(f.value); });
      box.appendChild(b);
    });
    // what the chosen shelf holds, in one line
    var about = state.shelf ? L.shelfInfo(d, state.shelf).about : "";
    $("shelf-about").hidden = !about;
    $("shelf-about").textContent = about;
    if (had !== null) {
      var again = Array.prototype.filter.call(box.children, function (b) { return b.getAttribute("data-value") === had; })[0];
      if (again) again.focus();
    }
  }

  function setShelf(value) {
    state.shelf = value;
    state.limit = CHUNK;
    syncUrl();
    load(false);
  }

  function fillSelect(select, firstLabel, facets, label, current) {
    var sig = firstLabel + "|" + facets.map(function (f) { return f.value + ":" + f.count + ":" + label(f); }).join(",");
    if (select.getAttribute("data-sig") !== sig) {
      select.textContent = "";
      var any = el("option", "", firstLabel);
      any.value = "";
      select.appendChild(any);
      facets.forEach(function (f) {
        var o = el("option", "", label(f) + " (" + num(f.count) + ")");
        o.value = f.value;
        select.appendChild(o);
      });
      select.setAttribute("data-sig", sig);
    }
    select.value = current;
    // a value that is not among the options (a link typed by hand) leaves the box on "all" rather than on a blank
    if (select.value !== current) select.value = "";
  }

  function renderFilters(d) {
    fillSelect($("f-state"), "All states", d.facets.state, function (f) { return STATES[f.value] || f.value; }, state.st);
    fillSelect($("f-basis"), "All rights", d.facets.basis, function (f) { return f.label || f.value; }, state.basis);
    $("sort").value = state.sort;
  }

  // ---- items ----

  function details(r) {
    var det = el("details");
    det.open = !!state.open[r.path];
    // an open block stays open when the list is drawn again
    det.addEventListener("toggle", function () { if (det.open) state.open[r.path] = 1; else delete state.open[r.path]; });
    det.appendChild(el("summary", "", "Details"));
    var dl = el("dl");
    var row = function (k, v, cls) {
      if (v === null || v === undefined || v === "") return;
      dl.appendChild(el("dt", "", k));
      dl.appendChild(el("dd", cls || "", v));
    };
    row("Path", r.path, "mono");
    // the id stays visible here because the search matches it
    row("Shelf", r.shelfTitle ? r.shelfTitle + " (" + r.shelf + ")" : r.shelf);
    row("Source", r.source);
    row("Rights", r.basis === null ? "None recorded (the file is not in the manifest)" : r.rightsLabel);
    row("Rights checked", r.checked);
    row("Added", r.added);
    row("Recorded SHA-256", r.sha256 ? r.sha256 + " (the bytes are not re-read here)" : null, "mono");
    row("Size", num(r.state === "changed" ? r.found : r.bytes) + " bytes" + (r.state === "changed" ? " on disk; " + num(r.bytes) + " recorded" : ""));
    if (r.zim) {
      var f = fromName(r.path);
      row("From the file name", [f.lang, f.edition ? "edition " + f.edition : ""].filter(Boolean).join(", "));
    }
    row("Note", r.note);
    det.appendChild(dl);
    return det;
  }

  function renderItem(r, d) {
    var bad = r.state === "missing" || r.state === "changed" || r.state === "unchecked";
    var li = el("li", "item" + (bad ? " bad" : r.state === "unlisted" ? " warn" : ""));
    var top = el("div", "row1");
    top.appendChild(marked(el("span", "title"), r.name));
    top.appendChild(el("span", "size", r.state === "changed" ? human(r.found) + " on disk, " + human(r.bytes) + " recorded" : human(r.bytes)));
    li.appendChild(top);
    var meta = el("div", "meta");
    if (r.state !== "held") meta.appendChild(pill(r.state === "unlisted" ? "warn" : "bad", STATES[r.state]));
    // fetch sets a download that failed the site's checksum aside under this name; it is not recorded and not to be trusted
    if (r.path.toLowerCase().slice(-13) === ".library-bad") meta.appendChild(pill("bad", "Failed its checksum"));
    // a settled basis is a plain fact; only an open rights question gets a badge
    if (r.basis === "unknown" || r.basis === null) meta.appendChild(pill("warn", r.rightsLabel));
    else meta.appendChild(el("span", "tagtext", r.rightsLabel));
    meta.appendChild(el("span", "tagtext", r.shelfTitle || r.shelf));
    if (r.zim) {
      var f = fromName(r.path);
      var bits = [f.lang, f.edition].filter(Boolean).join(" · ");
      meta.appendChild(el("span", "tagtext", bits ? "ZIM · " + bits : "ZIM"));
    }
    li.appendChild(meta);
    li.appendChild(marked(el("div", "path"), r.path));
    // the reason for an open rights question stays visible; every other note is under Details
    if (r.basis === "unknown" && r.note) li.appendChild(marked(el("div", "note"), r.note));
    var actions = el("div", "actions");
    if (r.zim && r.state === "held" && d.kiwix.listening) {
      var open = el("a", "open", "Open in the reader");
      open.href = d.kiwix.url + "content/" + encodeURIComponent(zimName(r.path));
      open.target = "_blank";
      open.rel = "noopener noreferrer";
      actions.appendChild(open);
    }
    li.appendChild(details(r));
    if (actions.children.length) li.appendChild(actions);
    return li;
  }

  function renderItems(d) {
    $("items-section").hidden = false;
    var rows = L.sortRows(d.rows, state.sort, d.facets.shelf.map(function (f) { return f.value; }));

    var narrowed = state.q || state.shelf || state.st || state.basis;
    var shown = Math.min(rows.length, state.limit);
    var text;
    if (d.total === 0) text = "No items.";
    else if (!narrowed) text = shown < rows.length ? "Showing " + num(shown) + " of " + plural(rows.length, "item", "items") + "." : plural(rows.length, "item", "items") + ".";
    else text = num(d.matched) + " of " + plural(d.total, "item", "items") + " match" + (state.q ? " “" + state.q + "”" : "") + (shown < rows.length ? ", showing " + num(shown) + "." : ".");
    var count = $("count");
    if (count.textContent !== text) count.textContent = text;

    var empty = $("empty");
    if (d.matched === 0) {
      empty.hidden = false;
      if (d.total === 0) {
        $("empty-text").textContent = "The manifest lists no items and the library folder holds no other files. To record files that are in it:";
        $("empty-cmd").hidden = false;
        $("empty-cmd").textContent = 'library add . --root "' + d.root + '" --source <address> --basis <basis> --apply';
        $("clear").hidden = true;
      } else {
        var parts = L.narrowingParts(state.q, state.shelf ? L.shelfInfo(d, state.shelf).title : "", state.st, state.basis, d.facets);
        $("empty-text").textContent = "No item matches " + parts.join(" with ") + ". Every word must appear in the name, path, shelf, source, note, rights or state.";
        $("empty-cmd").hidden = true;
        $("clear").hidden = false;
      }
    } else {
      empty.hidden = true;
    }

    var list = $("items");
    list.textContent = "";
    rows.slice(0, shown).forEach(function (r) { list.appendChild(renderItem(r, d)); });
    var more = $("more");
    if (shown < rows.length) {
      more.hidden = false;
      more.textContent = "Show " + num(Math.min(CHUNK, rows.length - shown)) + " more (" + num(rows.length - shown) + " left)";
    } else {
      more.hidden = true;
    }
  }

  // ---- drive, to do ----

  function tile(value, label, kind) {
    var t = el("div", "tile" + (kind ? " " + kind : ""));
    t.appendChild(el("div", "v", value));
    t.appendChild(el("div", "l", label));
    return t;
  }

  function renderDrive(d) {
    $("drive-section").hidden = false;
    var box = $("tiles");
    box.textContent = "";
    L.tilesFor(d).forEach(function (t) { box.appendChild(tile(t.value, t.label, t.kind)); });
  }

  function renderTodo(d) {
    var sec = $("todo-section");
    if (!d.todo.length) { sec.hidden = true; return; }
    sec.hidden = false;
    var hint = plural(d.todo.length, "item", "items") + " on the shelf list, about " + human(d.todoBytes) + " of known size";
    if (d.todoUnknown) hint += " (" + plural(d.todoUnknown, "item has", "items have") + " no size, so the real total is larger)";
    var free = d.free === null ? "" : "; " + human(d.free) + " free on the drive";
    $("todo-hint").textContent = hint + free + ". Nothing here is fetched by this window.";
    var list = $("todo");
    list.textContent = "";
    d.todo.forEach(function (t) {
      var li = el("li");
      li.appendChild(el("span", "t-name", t.name));
      li.appendChild(el("span", "tagtext", L.shelfInfo(d, t.shelf).title));
      li.appendChild(el("span", "tagtext", t.method));
      if (t.why) li.appendChild(pill("warn", t.why));
      li.appendChild(el("span", "t-size", t.bytes === null ? "size unknown" : human(t.bytes)));
      list.appendChild(li);
    });
  }

  function render() {
    renderBanner();
    renderStamp();
    var d = state.data;
    if (!d) return;
    $("root").textContent = d.root;
    renderChip(d);
    renderFlags(d);
    renderRead(d);
    renderDoors(d);
    renderFilters(d);
    renderItems(d);
    renderDrive(d);
    renderTodo(d);
  }

  // ---- loading, url ----

  function queryString(fresh) {
    var p = new URLSearchParams();
    if (state.q) p.set("q", state.q);
    if (state.shelf) p.set("shelf", state.shelf);
    if (state.st) p.set("state", state.st);
    if (state.basis) p.set("basis", state.basis);
    if (fresh) p.set("fresh", "1");
    var s = p.toString();
    return s ? "?" + s : "";
  }

  // The view is the address: a link or a bookmark reopens it. replaceState, so typing does not fill the history.
  function syncUrl() {
    var p = new URLSearchParams();
    if (state.q) p.set("q", state.q);
    if (state.shelf) p.set("shelf", state.shelf);
    if (state.st) p.set("state", state.st);
    if (state.basis) p.set("basis", state.basis);
    if (state.sort !== "shelf") p.set("sort", state.sort);
    if (state.theme) p.set("theme", state.theme);
    if (state.size !== "normal") p.set("size", state.size);
    if (!state.keys) p.set("keys", "off");
    var s = p.toString();
    try { history.replaceState(null, "", location.pathname + (s ? "?" + s : "")); } catch (e) { /* a view that cannot be linked still works */ }
  }

  // A filter the library does not offer (a hand-typed link, or a value whose rows are gone) is dropped, or spelled the way the library spells it (Logic.reconcile), so the controls and the
  // list never disagree. True when something changed and the list has to be asked for again.
  function reconcile(d) {
    var r = L.reconcile({ shelf: state.shelf, st: state.st, basis: state.basis }, d.facets);
    if (r.changed) {
      state.shelf = r.next.shelf;
      state.st = r.next.st;
      state.basis = r.next.basis;
      syncUrl();
    }
    return r.changed;
  }

  function load(fresh, after) {
    var seq = ++state.seq;
    var asked = queryString(false);
    var ctl = new AbortController();
    var timer = setTimeout(function () { ctl.abort(); }, TIMEOUT_MS);
    fetch("/api/library" + queryString(fresh), { cache: "no-store", signal: ctl.signal }).then(function (res) {
      return res.json().catch(function () { return { error: "The answer was not JSON." }; }).then(function (body) { return { res: res, body: body }; });
    }).then(function (r) {
      if (seq !== state.seq) return;
      if (!r.res.ok || r.body.error) {
        var message = "Could not read the library: " + (r.body.error || "HTTP " + r.res.status);
        var again = message === state.error;
        state.error = message;
        // the same failure on the next poll moves only the stamp: no new announcement, no rebuilt page
        if (again) renderStamp(); else render();
      } else {
        var recovered = !!state.error;
        state.error = null;
        if (reconcile(r.body)) { load(false, after); return; }
        var copy = Object.assign({}, r.body);
        delete copy.generatedAtEpoch;
        delete copy.free;
        // the filters are part of what is drawn (the pressed shelf, the chosen options), so they are part of "nothing changed"
        var sig = asked + JSON.stringify(copy);
        var same = sig === state.sig;
        state.data = r.body;
        state.sig = sig;
        if (same && !recovered && !after) {
          // only the read time or the free space moved: update those, leave focus, open blocks and announcements alone
          renderStamp();
          renderDrive(r.body);
          renderTodo(r.body);
        } else {
          render();
        }
      }
      if (after) after();
    }).catch(function (e) {
      if (seq !== state.seq) return;
      var message = e && e.name === "AbortError" ? "The window did not answer in " + TIMEOUT_MS / 1000 + " seconds." : "Could not reach the window's server.";
      var again = message === state.error;
      state.error = message;
      if (again) renderStamp(); else render();
    }).then(function () { clearTimeout(timer); });
  }

  function setSize(value) {
    state.size = SIZES.indexOf(value) === -1 ? "normal" : value;
    if (state.size === "normal") document.documentElement.removeAttribute("data-size");
    else document.documentElement.setAttribute("data-size", state.size);
    $("size").textContent = "Text size: " + state.size;
  }

  // ---- events ----

  $("refresh").addEventListener("click", function () {
    $("stamp").textContent = "Reading…";
    load(true);
  });
  $("sort").addEventListener("change", function (e) { state.sort = e.target.value; syncUrl(); if (state.data) renderItems(state.data); });
  $("f-state").addEventListener("change", function (e) { state.st = e.target.value; state.limit = CHUNK; syncUrl(); load(false); });
  $("f-basis").addEventListener("change", function (e) { state.basis = e.target.value; state.limit = CHUNK; syncUrl(); load(false); });
  $("q").addEventListener("input", function (e) {
    state.q = e.target.value.trim();
    state.limit = CHUNK;
    syncUrl();
    clearTimeout(state.debounce);
    state.debounce = setTimeout(function () { load(false); }, 200);
  });
  $("q").addEventListener("keydown", function (e) {
    if (e.key === "Escape" && $("q").value) {
      e.preventDefault();
      $("q").value = "";
      state.q = "";
      syncUrl();
      load(false);
    }
  });
  $("clear").addEventListener("click", function () {
    state.q = ""; state.shelf = ""; state.st = ""; state.basis = ""; state.limit = CHUNK;
    $("q").value = "";
    syncUrl();
    load(false, function () { $("q").focus(); });
  });
  $("more").addEventListener("click", function () {
    var before = $("items").children.length;
    state.limit += CHUNK;
    if (!state.data) return;
    renderItems(state.data);
    // the button that was pressed may have hidden itself: keep the place by moving to the first new item
    if ($("more").hidden) {
      var first = $("items").children[before];
      var summary = first && first.querySelector("summary");
      if (summary) summary.focus();
    }
  });
  $("size").addEventListener("click", function () {
    setSize(SIZES[(SIZES.indexOf(state.size) + 1) % SIZES.length]);
    syncUrl();
  });
  $("keys").addEventListener("change", function (e) { state.keys = e.target.checked; syncUrl(); });
  document.addEventListener("keydown", function (e) {
    if (!state.keys || e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey) return;
    var tag = document.activeElement ? document.activeElement.tagName : "";
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
    e.preventDefault();
    $("q").focus();
  });
  window.addEventListener("beforeprint", function () {
    Array.prototype.forEach.call(document.querySelectorAll("details"), function (d) { d.open = true; });
  });
  document.addEventListener("visibilitychange", function () { if (!document.hidden) load(true); });
  setInterval(renderStamp, 10000);
  state.timer = setInterval(function () { if (!document.hidden) load(true); }, POLL_MS);

  // ---- start: the address says what to show ----

  var params = new URLSearchParams(location.search);
  var theme = params.get("theme");
  if (theme === "light" || theme === "dark") {
    state.theme = theme;
    document.documentElement.setAttribute("data-theme", theme);
  }
  var take = function (name) { return (params.get(name) || "").slice(0, 200); };
  state.q = take("q").trim();
  state.shelf = take("shelf");
  state.st = Object.prototype.hasOwnProperty.call(STATES, params.get("state")) ? params.get("state") : "";
  state.basis = /^[a-z0-9-]{1,30}$/.test(params.get("basis") || "") ? params.get("basis") : "";
  if (SORTS.indexOf(params.get("sort")) !== -1) state.sort = params.get("sort");
  if (params.get("keys") === "off") { state.keys = false; $("keys").checked = false; }
  setSize(params.get("size"));
  $("q").value = state.q;
  load(true);
})();
