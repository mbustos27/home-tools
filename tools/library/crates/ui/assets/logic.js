"use strict";
// The page's rules, with no DOM: wording, numbers, which flags and tiles to show, sorting, search highlighting spans and filter reconciliation. app.js draws what these return;
// crates/ui/tests/page_logic.js checks them under Node, so none of this is verified only by eye.
(function (root) {
  var STATES = { held: "Held", missing: "Missing", changed: "Size changed", unchecked: "Could not be checked", unlisted: "Not listed" };

  function num(n) { return Number(n).toLocaleString("en-US"); }

  // Binary units, the same spelling `library status` prints.
  function human(bytes) {
    if (bytes === null || bytes === undefined) return "unknown";
    var units = ["B", "KB", "MB", "GB", "TB"];
    var v = bytes, i = 0;
    while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
    return (i === 0 ? String(Math.round(v)) : v.toFixed(1)) + " " + units[i];
  }

  function plural(n, one, many) { return num(n) + " " + (n === 1 ? one : many); }

  function age(seconds) {
    if (seconds < 5) return "just now";
    if (seconds < 90) return seconds + " s ago";
    if (seconds < 5400) return Math.round(seconds / 60) + " min ago";
    return Math.round(seconds / 3600) + " h ago";
  }

  // Something about this row a person should look at.
  function needsLook(row) {
    return row.state !== "held" || row.basis === null || row.basis === "unknown";
  }

  // What the file name says: language and edition ("wikipedia_en_all_nopic_2026-06.zim"). Labelled "from the file name" wherever it is shown.
  function fromName(path) {
    var file = path.split("/").pop();
    var out = {};
    var d = file.match(/_(\d{4}-\d{2})[a-z]{0,2}\.zim/i);
    if (d) out.edition = d[1];
    var l = file.match(/_([a-z]{2,3})(?:-[a-z]+)?_/);
    if (l) {
      var name = null;
      try { name = new Intl.DisplayNames(["en"], { type: "language" }).of(l[1]); } catch (e) { name = null; }
      // an unknown code comes back unchanged ("big", "all"): that is a word in the name, not a language
      if (name && name.toLowerCase() !== l[1].toLowerCase()) out.lang = name;
    }
    return out;
  }

  // The name kiwix-serve gives a ZIM it was handed as a file: the file name without .zim, spaces as "_" and "+" as "plus" (libkiwix, getHumanReadableIdFromPath).
  function zimName(path) {
    return path.split("/").pop().replace(/\.zim[a-z]*$/i, "").replace(/ /g, "_").replace(/\+/g, "plus");
  }

  // The stretches of `text` that hold a search word, as sorted, non-overlapping [start, end] pairs (letter case ignored; the words are matched as plain text, never as a pattern).
  function markSpans(text, query) {
    var words = String(query || "").toLowerCase().split(/\s+/).filter(Boolean);
    var lower = text.toLowerCase();
    var found = [];
    words.forEach(function (w) {
      var from = 0, at;
      while ((at = lower.indexOf(w, from)) !== -1) { found.push([at, at + w.length]); from = at + w.length; }
    });
    found.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
    var merged = [];
    found.forEach(function (s) {
      var last = merged[merged.length - 1];
      if (last && s[0] <= last[1]) last[1] = Math.max(last[1], s[1]);
      else merged.push([s[0], s[1]]);
    });
    return merged;
  }

  // A filter the library does not offer (a hand-typed link, or a value whose rows are gone) is dropped, or spelled the way the library spells it, so the controls and the list never disagree.
  // `current` is {shelf, st, basis}; `facets` is {shelf, state, basis}, each a list of {value}. Returns {next, changed}.
  function reconcile(current, facets) {
    var next = { shelf: current.shelf, st: current.st, basis: current.basis };
    var changed = false;
    [["shelf", facets.shelf], ["st", facets.state], ["basis", facets.basis]].forEach(function (pair) {
      var value = next[pair[0]];
      if (!value) return;
      var exact = pair[1].filter(function (f) { return f.value === value; })[0];
      if (exact) return;
      var loose = pair[1].filter(function (f) { return f.value.toLowerCase() === value.toLowerCase(); })[0];
      next[pair[0]] = loose ? loose.value : "";
      changed = true;
    });
    return { next: next, changed: changed };
  }

  // The rows in the order asked for. `shelfOrder` is the shelf buttons' order; a shelf not in it, or a row the shelf list does not name, comes last.
  function sortRows(rows, mode, shelfOrder) {
    var byName = function (a, b) { return a.name.toLowerCase().localeCompare(b.name.toLowerCase()); };
    var rank = function (r) { return r.rank === null || r.rank === undefined ? 1e9 : r.rank; };
    var place = function (r) { var i = shelfOrder.indexOf(r.shelf); return i < 0 ? 1e9 : i; };
    var by = {
      shelf: function (a, b) { return place(a) - place(b) || rank(a) - rank(b) || byName(a, b); },
      size: function (a, b) { return b.bytes - a.bytes; },
      name: byName,
      added: function (a, b) { return (b.added || "").localeCompare(a.added || "") || byName(a, b); },
      look: function (a, b) { return (needsLook(b) ? 1 : 0) - (needsLook(a) ? 1 : 0) || b.bytes - a.bytes; }
    };
    return rows.slice().sort(by[mode] || by.shelf);
  }

  // The flags, in the order they are shown. Each is {kind, tag, text, which, value}: `which` and `value` say what its Show button filters by (empty when there is nothing to show).
  function flagsFor(d) {
    var out = [];
    var t = d.totals;
    var add = function (kind, tag, text, which, value) { out.push({ kind: kind, tag: tag, text: text, which: which || "", value: value || "" }); };
    if (d.unreadable.length) {
      var first = d.unreadable[0];
      add("bad", "Unreadable", plural(d.unreadable.length, "folder or file", "folders or files") + " could not be read, so this picture is incomplete: " + first.path + " (" + first.why + ")" + (d.unreadable.length > 1 ? " and more." : "."));
    }
    if (t.unchecked) add("bad", "Could not be checked", plural(t.unchecked, "listed file lies", "listed files lie") + " under folders that could not be read, so " + (t.unchecked === 1 ? "it" : "they") + " could not be checked.", "st", "unchecked");
    if (t.missing) add("bad", "Missing", plural(t.missing, "listed file is", "listed files are") + " not on the drive.", "st", "missing");
    if (t.changed) add("bad", "Size changed", plural(t.changed, "file is", "files are") + " a different size than recorded (unfinished or changed).", "st", "changed");
    if (d.partials.length) {
      var sofar = d.partials.reduce(function (n, p) { return n + p.bytes; }, 0);
      add("warn", "Unfinished", plural(d.partials.length, "download has", "downloads have") + " not finished (" + human(sofar) + " so far); fetch continues them: " + d.partials[0].path + (d.partials.length > 1 ? " and more." : "."));
    }
    if (t.unlisted) add("warn", "Not listed", plural(t.unlisted, "file is", "files are") + " on the drive but not in the manifest." + (d.unreadable.length ? " Files in folders that could not be read are not counted." : ""), "st", "unlisted");
    if (t.unsettled) add("warn", "Rights not confirmed", plural(t.unsettled, "item has", "items have") + " no settled rights basis.", "basis", "unknown");
    return out;
  }

  // The drive tiles, each {value, label, kind}. A read that was incomplete says so in the labels and never shows the trouble tile as calm.
  function tilesFor(d) {
    var t = d.totals;
    var partial = d.unreadable.length > 0;
    var trouble = t.missing + t.changed + t.unchecked;
    return [
      { value: num(t.items), label: "listed in the manifest", kind: "" },
      { value: human(t.heldBytes), label: partial ? "held, in the part that was read" : "held at the recorded size", kind: "" },
      { value: d.free === null ? "unknown" : human(d.free), label: "free on the drive", kind: "" },
      { value: num(t.zims), label: "ZIM files held", kind: "" },
      { value: num(t.unsettled), label: "rights not confirmed", kind: t.unsettled ? "warn" : "" },
      { value: num(trouble), label: partial ? "missing, changed or not checkable, in the part that was read" : "missing, changed or not checkable", kind: trouble || partial ? "bad" : "" }
    ];
  }

  // What a search that found nothing names: the words and each filter that was set, so a person can see what to loosen.
  function narrowingParts(q, shelf, st, basis, facets) {
    var label = function (list, value) { var f = list.filter(function (x) { return x.value === value; })[0]; return f ? (f.label || STATES[value] || f.value) : value; };
    var parts = [];
    if (q) parts.push("“" + q + "”");
    if (shelf) parts.push("shelf " + shelf);
    if (st) parts.push("state " + label(facets.state, st));
    if (basis) parts.push("rights " + label(facets.basis, basis));
    return parts;
  }

  // A shelf's reader-facing title and one-line description from the answer's `shelfInfo`; a shelf the titles file does not name shows its id.
  function shelfInfo(d, id) {
    var found = (d.shelfInfo || []).filter(function (s) { return s.shelf === id; })[0];
    return { title: found && found.title ? found.title : id, about: found && found.about ? found.about : "" };
  }

  var api = {
    shelfInfo: shelfInfo, STATES: STATES, num: num, human: human, plural: plural, age: age, needsLook: needsLook, fromName: fromName, zimName: zimName,
    markSpans: markSpans, reconcile: reconcile, sortRows: sortRows, flagsFor: flagsFor, tilesFor: tilesFor, narrowingParts: narrowingParts
  };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.Logic = api;
})(typeof window !== "undefined" ? window : this);
