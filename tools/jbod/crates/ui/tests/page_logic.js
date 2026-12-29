// The window's decision logic under Node: what the top line says, in every state the page can be in. Run by `tests/page.rs`; exits 1 with the failures listed.
"use strict";
const assert = require("node:assert/strict");
const path = require("node:path");
const page = require(path.join(__dirname, "..", "assets", "app.js"));

const NOW = 1_800_000_000;
const sources = () => ({ inventory: { state: "read" }, live: { state: "read" }, events: { state: "read" }, guard: { state: "read" }, history: { state: "read" } });
const drive = (verdict) => ({ connected: true, verdict, name: "D", id: "d" });
const item = (severity, driveId) => ({ severity, driveId: driveId || "", drive: driveId ? "D" : "", code: "x", subject: "s", id: "abcd" });

function status(verdict, items, drives) {
  return { verdict, needsAttention: items || [], sources: sources(), drives: drives || [drive("OK")], freshness: { oldestSmartAgeHours: 4 }, acknowledged: [] };
}
const env = (s, over) => Object.assign({ status: s, error: null, generatedAtEpoch: NOW - 5, ageSeconds: 5, collecting: false, version: "1" }, over || {});

const failures = [];
function test(name, fn) {
  try { fn(); } catch (e) { failures.push(name + ": " + e.message); }
}

test("a fresh OK picture says OK", () => {
  const l = page.fleetLine(env(status("OK")), null, NOW);
  assert.match(l.text, /^OK: 1 drive OK/);
  assert.equal(l.family, "ok");
});

test("a fresh picture that needs attention says so, with the family of its worst item", () => {
  const l = page.fleetLine(env(status("ATTENTION", [item("warn", "d1")], [drive("WARN")])), null, NOW);
  assert.match(l.text, /^Needs attention: 1 drive needs attention/);
  assert.equal(l.family, "warn");
});

test("a failed newest read turns OK into 'Could not tell' and repeats what the last picture said", () => {
  const l = page.fleetLine(env(status("OK"), { error: "the inventory could not be read" }), null, NOW);
  assert.match(l.text, /^Could not tell: the newest read failed\. The last picture said: OK:/);
  assert.equal(l.family, "unknown");
});

test("a picture that was not refreshed is not shown as OK", () => {
  const old = env(status("OK"), { generatedAtEpoch: NOW - (page.STALE_AFTER_S + 1) });
  const l = page.fleetLine(old, null, NOW);
  assert.match(l.text, /^Could not tell: the picture has not been refreshed/);
  assert.notEqual(l.family, "ok");
  const edge = page.fleetLine(env(status("OK"), { generatedAtEpoch: NOW - page.STALE_AFTER_S }), null, NOW);
  assert.match(edge.text, /^OK:/, "exactly at the limit is still current");
});

test("a picture with no age is not shown as OK", () => {
  const l = page.fleetLine(env(status("OK"), { generatedAtEpoch: null }), null, NOW);
  assert.match(l.text, /^Could not tell/);
});

test("a server that cannot be reached is 'Could not tell' with a fixed text, so the live line does not repeat itself", () => {
  const a = page.fleetLine(env(status("OK")), "Failed to fetch", NOW);
  const b = page.fleetLine(env(status("OK"), { generatedAtEpoch: NOW - 500 }), "Failed to fetch", NOW + 400);
  assert.match(a.text, /^Could not tell: this window could not reach the suite\. The last picture said: OK:/);
  assert.equal(a.text, b.text);
});

test("the louder families of the last picture are kept, never softened to 'unknown'", () => {
  for (const f of ["alert", "fail", "warn"]) {
    const s = status("ATTENTION", [item(f, "d1")], [drive("WARN")]);
    const l = page.fleetLine(env(s, { error: "x" }), null, NOW);
    assert.equal(l.family, f === "fail" ? "failing" : f);
  }
});

test("no picture yet: reading, or could not tell when the first read failed or the server is gone", () => {
  assert.equal(page.fleetLine(null, null, NOW).text, "Reading the drives…");
  assert.equal(page.fleetLine({ status: null, error: null }, null, NOW).text, "Reading the drives…");
  assert.match(page.fleetLine({ status: null, error: "boom" }, null, NOW).text, /^Could not tell: the first read failed/);
  assert.match(page.fleetLine(null, "HTTP 421", NOW).text, /^Could not tell: this window could not reach the suite/);
});

test("never calmer: whatever the state, OK appears only for a verdict OK, fresh, error-free picture", () => {
  const pictures = [status("OK"), status("ATTENTION", [item("warn", "d1")], [drive("WARN")]), status("UNKNOWN", [item("unknown")], [drive("UNKNOWN")])];
  for (const s of pictures) {
    for (const over of [{}, { error: "e" }, { generatedAtEpoch: NOW - 1000 }, { generatedAtEpoch: null }]) {
      for (const failed of [null, "down"]) {
        const l = page.fleetLine(env(s, over), failed, NOW);
        const calm = /^OK:/.test(l.text);
        const allowed = s.verdict === "OK" && !over.error && over.generatedAtEpoch === undefined && !failed;
        assert.equal(calm, allowed, JSON.stringify({ v: s.verdict, over, failed, text: l.text }));
        if (s.verdict !== "OK") { assert.doesNotMatch(l.text, /^OK:/); }
      }
    }
  }
});

test("a standing condition never changes an OK sentence's meaning, only adds to it", () => {
  const s = status("OK", [item("standing", "d1")]);
  const l = page.fleetLine(env(s), null, NOW);
  assert.match(l.text, /^OK: 1 drive OK, 1 standing condition listed;/);
});

test("an unread input is counted, not hidden", () => {
  const s = status("UNKNOWN", [item("unknown")]);
  s.sources.live = { state: "failed" };
  assert.match(page.fleetSentence(s), /4 of 5 inputs read/);
  assert.match(page.fleetSentence(s), /^Could not tell: 1 thing could not be checked/);
});

test("durations are coarse and exact at the edges", () => {
  assert.equal(page.duration(5), "5 s");
  assert.equal(page.duration(89), "89 s");
  assert.equal(page.duration(90), "2 min");
  assert.equal(page.duration(5400), "2 h");
  assert.equal(page.duration(172800), "2 d");
});

// a 2 x 2 grid of cards, then a lone button under the left one
const R = (x, y) => ({ x, y, w: 100, h: 40 });
const grid = [R(0, 0), R(120, 0), R(0, 60), R(120, 60), R(0, 140)];

test("controller: each direction goes to the nearest thing that way, and stays put at an edge", () => {
  assert.equal(page.padStep(grid, 0, "right"), 1);
  assert.equal(page.padStep(grid, 0, "down"), 2);
  assert.equal(page.padStep(grid, 3, "left"), 2);
  assert.equal(page.padStep(grid, 3, "up"), 1);
  assert.equal(page.padStep(grid, 2, "down"), 4);
  assert.equal(page.padStep(grid, 0, "up"), -1);
  assert.equal(page.padStep(grid, 1, "right"), -1);
  assert.equal(page.padStep(grid, 4, "down"), -1);
});

test("controller: something in line is nearer than something closer but off to the side", () => {
  const rects = [R(0, 0), R(400, 50), R(0, 200)];
  assert.equal(page.padStep(rects, 0, "down"), 2, "straight down beats a nearer thing far to the right");
});

test("controller: overlapping the current thing beats being nearer but off to one side", () => {
  const rects = [R(0, 0), { x: 60, y: 100, w: 100, h: 40 }, { x: 110, y: 30, w: 100, h: 40 }];
  assert.equal(page.padStep(rects, 0, "down"), 1);
});

test("controller: it starts on something showing even when something off screen has a nearer middle", () => {
  assert.equal(page.padStart([{ x: 0, y: -300, w: 100, h: 40 }, { x: 0, y: 700, w: 100, h: 2000 }], 0, 800), 1);
});

test("controller: nothing focused or nothing to go to is -1, never a crash", () => {
  assert.equal(page.padStep([], 0, "down"), -1);
  assert.equal(page.padStep(grid, -1, "down"), -1);
  assert.equal(page.padStep(grid, 99, "down"), -1);
  assert.equal(page.padStart([], 0, 800), -1);
});

test("controller: it starts at what is showing, nearest the middle, before anything off screen", () => {
  const rects = [R(0, 10), R(0, 380), R(0, 1500)];
  assert.equal(page.padStart(rects, 0, 800), 1);
  assert.equal(page.padStart([R(0, 1500), R(0, 2000)], 0, 800), 0, "with nothing showing it is still somewhere");
  assert.equal(page.padStart([R(300, 380), R(0, 380)], 0, 800), 1, "the leftmost on a tie");
});

// ---- the crew: the rat itself is worked out by the suite (jbod_core::crew, tested there); the page only lists the commands that belong to a drive
test("crew: a drive's commands are the suite's own next steps for its own findings, each once, and nothing is invented", () => {
  const steps = [{ id: "read-smart", command: "run-a" }, { id: "view-status", command: "jbod status" }, { id: "backup-day", command: "run-b" }];
  const s = {
    nextSteps: steps,
    needsAttention: [
      { severity: "warn", driveId: "d1", steps: ["read-smart", "view-status"] },
      { severity: "unknown", driveId: "d1", steps: ["read-smart"] },
      { severity: "warn", driveId: "", steps: ["backup-day"] },
      { severity: "standing", driveId: "d1", steps: ["backup-day"] },
      { severity: "warn", driveId: "d2", steps: ["view-status", "no-such-step"] }
    ]
  };
  assert.deepEqual(page.crewSteps(s, { id: "d1" }).map((n) => n.id), ["read-smart", "view-status"], "deduplicated, in listed order, no standing or unattached entry");
  assert.deepEqual(page.crewSteps(s, { id: "d2" }).map((n) => n.id), ["view-status"], "a step the suite did not list is not shown");
  assert.deepEqual(page.crewSteps(s, { id: "d3" }), []);
});

test("crew: commands for junk input are none, never a crash", () => {
  [undefined, null, {}, [], 5, { nextSteps: 3, needsAttention: 3 }, { nextSteps: [null, 1, { id: 5 }, { id: "a" }], needsAttention: [null, 2, { driveId: "d", steps: "a" }, { driveId: "d", steps: ["a"] }] }].forEach((s) => {
    [undefined, null, {}, { id: "d" }, { id: 5 }, "d"].forEach((d) => { assert.doesNotThrow(() => page.crewSteps(s, d)); assert.ok(Array.isArray(page.crewSteps(s, d))); });
  });
  assert.deepEqual(page.crewSteps({ nextSteps: [{ id: "a" }], needsAttention: [{ driveId: "d", steps: ["a"] }] }, { id: "d" }), [], "a step with no command is not a command");
});

test("the drop history is only spoken of when the suite says it kept it", () => {
  assert.equal(page.dropsKind({ state: "kept" }), "kept");
  assert.equal(page.dropsKind({ state: "stale" }), "stale");
  for (const d of [undefined, null, "kept", 3, {}, { state: "not-kept" }, { state: "unreadable" }, { state: "something new" }]) {
    assert.equal(page.dropsKind(d), "unavailable", JSON.stringify(d));
  }
});

test("a quiet drop history speaks of the last 14 days and never of the whole ledger", () => {
  const quiet = { state: "kept", coveredFrom: "2026-10-07T12:00:00", incidents14d: 0, lesser14d: 0, findings: [] };
  assert.equal(page.dropsTotals(quiet), "No storage incident in the last 14 days.");
  assert.doesNotMatch(page.dropsTotals(quiet), /since|ledger/);
});

test("a drop history with a hole is never called quiet", () => {
  const holed = { state: "kept", incidents14d: 0, lesser14d: 0, findings: [{ code: "drop-history-unavailable", text: "Drop history: gap." }] };
  assert.match(page.dropsTotals(holed), /in the part of the history that could be read: it has holes/);
  const counted = { state: "kept", incidents24h: 1, incidents14d: 2, wholeEnclosure14d: 1, lesser14d: 0, findings: [] };
  assert.equal(page.dropsTotals(counted), "Last 24 h: 1 drop; last 14 days: 2 drops, 1 of them the whole dock.");
});

if (failures.length) {
  console.error(failures.join("\n"));
  process.exit(1);
}
console.log("page logic: all passed");
