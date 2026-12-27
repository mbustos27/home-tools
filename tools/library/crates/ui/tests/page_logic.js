"use strict";
// The page's rules under Node: `node tests/page_logic.js` from crates/ui. The Rust test `the_pages_rules_pass_their_node_tests` runs this when Node is installed.
const assert = require("assert");
const L = require("../assets/logic.js");

let ran = 0;
function test(name, fn) {
  try { fn(); ran++; } catch (e) { console.error("FAILED: " + name + "\n" + (e && e.stack || e)); process.exitCode = 1; }
}

const totals = (over) => Object.assign({ items: 17, heldBytes: 1024 * 1024, unsettled: 0, missing: 0, changed: 0, unchecked: 0, unlisted: 0, zims: 3 }, over || {});
const data = (over) => Object.assign({ totals: totals(), unreadable: [], partials: [], free: 5 * 1024 ** 3 }, over || {});

test("human uses binary steps with one decimal above bytes", () => {
  assert.strictEqual(L.human(0), "0 B");
  assert.strictEqual(L.human(1023), "1023 B");
  assert.strictEqual(L.human(1024), "1.0 KB");
  assert.strictEqual(L.human(1536), "1.5 KB");
  assert.strictEqual(L.human(49.1 * 1024 ** 3), "49.1 GB");
  assert.strictEqual(L.human(3 * 1024 ** 4), "3.0 TB");
  assert.strictEqual(L.human(5000 * 1024 ** 4), "5000.0 TB", "the unit stops at TB");
  assert.strictEqual(L.human(null), "unknown");
  assert.strictEqual(L.human(undefined), "unknown");
});

test("plural and num separate thousands and pick the word", () => {
  assert.strictEqual(L.plural(1, "item", "items"), "1 item");
  assert.strictEqual(L.plural(0, "item", "items"), "0 items");
  assert.strictEqual(L.plural(1834, "item", "items"), "1,834 items");
});

test("age steps from seconds to hours", () => {
  assert.strictEqual(L.age(0), "just now");
  assert.strictEqual(L.age(4), "just now");
  assert.strictEqual(L.age(30), "30 s ago");
  assert.strictEqual(L.age(89), "89 s ago");
  assert.strictEqual(L.age(120), "2 min ago");
  assert.strictEqual(L.age(5399), "90 min ago");
  assert.strictEqual(L.age(7200), "2 h ago");
});

test("fromName reads a language and an edition only when the name really has them", () => {
  assert.deepStrictEqual(L.fromName("zim/wikipedia_en_all_nopic_2026-06.zim"), { edition: "2026-06", lang: "English" });
  assert.deepStrictEqual(L.fromName("zim/gutenberg_es_all_2026-02.zim"), { edition: "2026-02", lang: "Spanish" });
  assert.deepStrictEqual(L.fromName("zim/wikipedia_en-simple_all_nopic_2026-09.zim"), { edition: "2026-09", lang: "English" });
  assert.deepStrictEqual(L.fromName("zim/terraria.wiki.gg_en_all_2026-07a.zim"), { edition: "2026-07", lang: "English" });
  // words that look like language codes are not languages
  assert.strictEqual(L.fromName("zim/the_big_book_2026-01.zim").lang, undefined);
  assert.strictEqual(L.fromName("zim/wikipedia_all_maxi_2026-06.zim").lang, undefined);
  assert.strictEqual(L.fromName("books/state-and-revolution.epub").lang, undefined);
  assert.deepStrictEqual(L.fromName("no-date.zim"), {});
});

test("zimName follows the reader's naming rule", () => {
  assert.strictEqual(L.zimName("zim/wikipedia_en_all_nopic_2026-06.zim"), "wikipedia_en_all_nopic_2026-06");
  assert.strictEqual(L.zimName("zim/My C++ Guide 2026-01.ZIM"), "My_Cplusplus_Guide_2026-01");
  assert.strictEqual(L.zimName("zim/split.zimaa"), "split");
  assert.strictEqual(L.zimName("plain"), "plain");
  assert.strictEqual(L.zimName("a/b/c.d.zim"), "c.d");
});

test("markSpans marks every word, ignores case, merges overlaps and never reads the query as a pattern", () => {
  assert.deepStrictEqual(L.markSpans("Wikipedia English", "wiki"), [[0, 4]]);
  assert.deepStrictEqual(L.markSpans("aXbxc", "x"), [[1, 2], [3, 4]]);
  assert.deepStrictEqual(L.markSpans("abcdef", "abc cde"), [[0, 5]], "overlapping words become one stretch");
  assert.deepStrictEqual(L.markSpans("abcdef", "bc abcdef"), [[0, 6]], "a word inside another is absorbed");
  assert.deepStrictEqual(L.markSpans("my c++ guide", "c++"), [[3, 6]]);
  assert.deepStrictEqual(L.markSpans("a.b (c)", ".* ["), [], "regex characters are plain text: '.*' does not match everything");
  assert.deepStrictEqual(L.markSpans("a.b (c)", "("), [[4, 5]], "and a bracket is found as the character it is");
  assert.deepStrictEqual(L.markSpans("anything", ""), []);
  assert.deepStrictEqual(L.markSpans("anything", "   "), []);
  assert.deepStrictEqual(L.markSpans("anything", undefined), []);
  assert.deepStrictEqual(L.markSpans("ababab", "ab"), [[0, 6]], "touching marks join");
  assert.deepStrictEqual(L.markSpans("aaa", "aa"), [[0, 2]], "a word is found again after its end, not after its start");
  assert.deepStrictEqual(L.markSpans("aaaa", "aa"), [[0, 4]]);
});

test("reconcile drops a filter the library does not offer and respells one that differs only by case", () => {
  const facets = { shelf: [{ value: "core" }, { value: "zim" }], state: [{ value: "held" }, { value: "missing" }], basis: [{ value: "cc-by-sa" }, { value: "unknown" }] };
  let r = L.reconcile({ shelf: "core", st: "held", basis: "unknown" }, facets);
  assert.deepStrictEqual([r.changed, r.next], [false, { shelf: "core", st: "held", basis: "unknown" }]);
  r = L.reconcile({ shelf: "", st: "", basis: "" }, facets);
  assert.strictEqual(r.changed, false);
  r = L.reconcile({ shelf: "ZIM", st: "Missing", basis: "Bogus" }, facets);
  assert.deepStrictEqual([r.changed, r.next], [true, { shelf: "zim", st: "missing", basis: "" }]);
  r = L.reconcile({ shelf: "gone", st: "changed", basis: "" }, facets);
  assert.deepStrictEqual([r.changed, r.next], [true, { shelf: "", st: "", basis: "" }], "a facet that vanished clears the filter");
  const input = { shelf: "X", st: "", basis: "" };
  L.reconcile(input, facets);
  assert.strictEqual(input.shelf, "X", "the input is not changed");
});

const rows = [
  { name: "Zeta", shelf: "novels", rank: null, bytes: 5, added: "2026-10-01", state: "held", basis: "cc0" },
  { name: "alpha", shelf: "core", rank: 4, bytes: 50, added: "2026-10-03", state: "held", basis: "cc-by-sa" },
  { name: "Beta", shelf: "core", rank: 1, bytes: 10, added: "2026-10-02", state: "missing", basis: "unknown" },
  { name: "Stray", shelf: "(top)", rank: null, bytes: 99, added: null, state: "unlisted", basis: null },
  { name: "Delta", shelf: "core", rank: null, bytes: 7, added: "2026-10-03", state: "held", basis: "unknown" }
];
const names = (list) => list.map((r) => r.name);

test("sortRows by shelf follows the buttons' order, then the shelf list's order, and puts the unnamed last", () => {
  assert.deepStrictEqual(names(L.sortRows(rows, "shelf", ["core", "novels"])), ["Beta", "alpha", "Delta", "Zeta", "Stray"]);
  assert.deepStrictEqual(names(L.sortRows(rows, "shelf", [])), ["Beta", "alpha", "Delta", "Stray", "Zeta"], "no shelf order known: the list's order, then by name");
  assert.strictEqual(names(L.sortRows(rows, "shelf", ["core", "novels"])).pop(), "Stray", "a shelf with no button goes last, not first");
});

test("sortRows by size, name, added and flagged", () => {
  assert.deepStrictEqual(names(L.sortRows(rows, "size", [])), ["Stray", "alpha", "Beta", "Delta", "Zeta"]);
  assert.deepStrictEqual(names(L.sortRows(rows, "name", [])), ["alpha", "Beta", "Delta", "Stray", "Zeta"]);
  assert.deepStrictEqual(names(L.sortRows(rows, "added", [])), ["alpha", "Delta", "Beta", "Zeta", "Stray"], "newest first, no date last, ties by name");
  assert.deepStrictEqual(names(L.sortRows(rows.slice().reverse(), "added", [])), ["alpha", "Delta", "Beta", "Zeta", "Stray"], "the same whichever way the rows arrive");
  assert.deepStrictEqual(names(L.sortRows(rows, "look", [])), ["Stray", "Beta", "Delta", "alpha", "Zeta"], "flagged first, larger first within each group");
  assert.deepStrictEqual(names(L.sortRows(rows, "nonsense", ["core", "novels"])), names(L.sortRows(rows, "shelf", ["core", "novels"])), "an unknown mode is shelf order");
  const before = names(rows);
  L.sortRows(rows, "size", []);
  assert.deepStrictEqual(names(rows), before, "the input is not reordered");
});

test("needsLook is true for any state but held and for rights that are unknown or absent", () => {
  assert.strictEqual(L.needsLook({ state: "held", basis: "cc0" }), false);
  assert.strictEqual(L.needsLook({ state: "held", basis: "unknown" }), true);
  assert.strictEqual(L.needsLook({ state: "held", basis: null }), true);
  for (const s of ["missing", "changed", "unchecked", "unlisted"]) assert.strictEqual(L.needsLook({ state: s, basis: "cc0" }), true, s);
});

test("a healthy library has no flags and calm tiles", () => {
  assert.deepStrictEqual(L.flagsFor(data()), []);
  const tiles = L.tilesFor(data());
  assert.deepStrictEqual(tiles.map((t) => t.kind), ["", "", "", "", "", ""]);
  assert.strictEqual(tiles[5].value, "0");
  assert.strictEqual(tiles[1].label, "held at the recorded size");
});

test("every trouble becomes a flag with its filter, in a fixed order", () => {
  const d = data({
    totals: totals({ missing: 1, changed: 2, unchecked: 3, unlisted: 4, unsettled: 7 }),
    unreadable: [{ path: "zim/locked", why: "access denied" }, { path: "x", why: "y" }],
    partials: [{ path: "zim/a.zim.library-part", bytes: 1024 }, { path: "zim/b.zim.library-part", bytes: 1024 }]
  });
  const f = L.flagsFor(d);
  assert.deepStrictEqual(f.map((x) => x.tag), ["Unreadable", "Could not be checked", "Missing", "Size changed", "Unfinished", "Not listed", "Rights not confirmed"]);
  assert.deepStrictEqual(f.map((x) => x.kind), ["bad", "bad", "bad", "bad", "warn", "warn", "warn"]);
  assert.deepStrictEqual(f.map((x) => [x.which, x.value]), [["", ""], ["st", "unchecked"], ["st", "missing"], ["st", "changed"], ["", ""], ["st", "unlisted"], ["basis", "unknown"]]);
  assert.ok(f[0].text.includes("zim/locked") && f[0].text.includes("access denied") && f[0].text.endsWith("and more."));
  assert.ok(f[4].text.startsWith("2 downloads have not finished (2.0 KB so far)"), f[4].text);
  assert.ok(f[5].text.includes("not counted"), "an incomplete read says the unlisted count is incomplete");
});

test("flag wording agrees in number", () => {
  const one = L.flagsFor(data({ totals: totals({ missing: 1, unchecked: 1, changed: 1, unlisted: 1, unsettled: 1 }) }));
  assert.ok(one.find((x) => x.tag === "Missing").text.startsWith("1 listed file is"));
  assert.ok(one.find((x) => x.tag === "Could not be checked").text.includes("so it could not"));
  assert.ok(one.find((x) => x.tag === "Size changed").text.startsWith("1 file is"));
  assert.ok(one.find((x) => x.tag === "Rights not confirmed").text.startsWith("1 item has"));
  const many = L.flagsFor(data({ totals: totals({ missing: 2, unchecked: 2 }) }));
  assert.ok(many.find((x) => x.tag === "Missing").text.startsWith("2 listed files are"));
  assert.ok(many.find((x) => x.tag === "Could not be checked").text.includes("so they could not"));
});

test("an incomplete read never leaves the trouble tile calm", () => {
  const d = data({ unreadable: [{ path: "zim/locked", why: "denied" }] });
  const tiles = L.tilesFor(d);
  assert.strictEqual(tiles[5].kind, "bad", "0 missing in the part that was read is still not fine");
  assert.ok(tiles[5].label.includes("in the part that was read"));
  assert.ok(tiles[1].label.includes("in the part that was read"));
});

test("the trouble tile counts missing, changed and unchecked together", () => {
  const t = L.tilesFor(data({ totals: totals({ missing: 1, changed: 2, unchecked: 4 }) }));
  assert.strictEqual(t[5].value, "7");
  assert.strictEqual(t[5].kind, "bad");
  assert.strictEqual(L.tilesFor(data({ totals: totals({ unsettled: 3 }) }))[4].kind, "warn");
});

test("unknown free space is said, not shown as zero", () => {
  assert.strictEqual(L.tilesFor(data({ free: null }))[2].value, "unknown");
  assert.strictEqual(L.tilesFor(data({ free: 0 }))[2].value, "0 B");
});

test("narrowingParts names the words and every filter that was set", () => {
  const facets = { state: [{ value: "missing" }], basis: [{ value: "unknown", label: "Rights not confirmed" }] };
  assert.deepStrictEqual(L.narrowingParts("", "", "", "", facets), []);
  assert.deepStrictEqual(L.narrowingParts("zzzz", "core", "missing", "unknown", facets), ["“zzzz”", "shelf core", "state Missing", "rights Rights not confirmed"]);
  assert.deepStrictEqual(L.narrowingParts("", "", "gone", "", facets), ["state gone"], "a value with no facet is named as written");
});

test("a shelf shows its title and description when the titles file names it, else its id", () => {
  const d = { shelfInfo: [{ shelf: "core", title: "Reference and guides", about: "Wikipedia and more" }, { shelf: "blank", title: "", about: "" }] };
  assert.deepStrictEqual(L.shelfInfo(d, "core"), { title: "Reference and guides", about: "Wikipedia and more" });
  assert.deepStrictEqual(L.shelfInfo(d, "novels"), { title: "novels", about: "" });
  assert.deepStrictEqual(L.shelfInfo(d, "blank"), { title: "blank", about: "" }, "an empty title falls back to the id");
  assert.deepStrictEqual(L.shelfInfo({}, "core"), { title: "core", about: "" }, "an answer with no titles at all still works");
});

test("human agrees with the shared cases the Rust formatter is tested against", () => {
  const lines = require("fs").readFileSync(require("path").join(__dirname, "../../core/tests/data/human.txt"), "utf8").split(/\r?\n/).filter((l) => l && !l.startsWith("#"));
  assert.ok(lines.length >= 20, "the shared cases were read");
  for (const line of lines) {
    const [bytes, expected] = line.split("\t");
    assert.strictEqual(L.human(Number(bytes)), expected, bytes + " bytes");
  }
});

console.log(ran + " page-logic tests ran" + (process.exitCode ? ", with failures" : ", all passed"));
