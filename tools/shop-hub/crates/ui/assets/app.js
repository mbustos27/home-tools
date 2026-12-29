// shop-hub window script. Served from this computer only. Every piece of store, carrier or
// email text is shown with textContent; nothing from the API is parsed as markup.
"use strict";

const MARK = "X-Shop-Hub";
const TABS = ["home", "packages", "watchlist", "compare", "deadlines", "alerts"];
const THEMES = ["system", "light", "dark"];
const SIZES = ["normal", "large", "xlarge"];
const POLL_MS = 60000;
const READ_TIMEOUT_MS = 20000;
const CHECK_TIMEOUT_MS = 150000;
const ACTION_TIMEOUT_MS = 60000;

const S = {
  tab: "home",
  group: "",
  alertsAll: false,
  theme: "system",
  size: "normal",
  notes: {},        // item id -> { cls, text }: the result of the last "Check now"
  confirmStop: null, // item id waiting for the second click on "Stop watching"
  sig: {},          // view -> the reads it was last drawn from
  readAt: {},       // view -> { at, failedAt }
  loading: {},      // view -> a load in progress
};

const $ = (id) => document.getElementById(id);

// ------------------------------------------------------------------ words

const CARRIERS = { ups: "UPS", usps: "USPS", fedex: "FedEx", dhl: "DHL", "amazon-logistics": "Amazon Logistics", ontrac: "OnTrac" };
const SERVICES = Object.assign({ ebay: "eBay", "shopify-catalog": "Shopify catalog" }, CARRIERS);
const CARRIER_SERVICES = ["ups", "usps", "fedex", "dhl", "ontrac", "amazon-logistics"];
const SHIP_TEXT = {
  "unknown": "Status not known",
  "label-created": "Label created",
  "in-transit": "In transit",
  "out-for-delivery": "Out for delivery",
  "delivered": "Delivered",
  "exception": "Problem",
  "return-to-sender": "Returning to sender",
};
const SHIP_PRIO = { "exception": 0, "return-to-sender": 0, "out-for-delivery": 1, "in-transit": 2, "label-created": 3, "unknown": 4, "delivered": 6 };
const STEPS = [["label-created", "Label created"], ["in-transit", "In transit"], ["out-for-delivery", "Out for delivery"], ["delivered", "Delivered"]];
const DEADLINE_KIND = { "return": "Return window", "warranty": "Warranty", "price-adjust": "Price adjustment", "custom": "Deadline" };
const AUTH = { maker: "Maker's own store", listed: "On the dealer list", unknown: "Not confirmed", doubtful: "Doubtful" };
const READ_SOURCE = {
  "shopify-product-js": "Shopify product page data",
  "shopify-ucp": "Store's UCP endpoint",
  "shopify-catalog": "Shopify catalog",
  "woo-store-api": "WooCommerce Store API",
  "json-ld": "Product data on the page (JSON-LD)",
  "open-graph": "Open Graph tags on the page",
  "ebay-browse": "eBay Browse API",
  "manual": "Typed in or from a research file",
};
// [style, glyph, label]
const ALERT_KIND = {
  "price-drop": ["ok", "↓", "Price drop"],
  "below-target": ["ok", "◎", "At or below target"],
  "back-in-stock": ["ok", "↺", "Back in stock"],
  "delivered": ["ok", "✓", "Delivered"],
  "shipment-problem": ["bad", "!", "Package problem"],
  "deadline-soon": ["warn", "◷", "Deadline soon"],
  "check-stopped": ["bad", "■", "Check stopped"],
};
const PRICE_ALERTS = ["price-drop", "below-target", "back-in-stock"];

// ------------------------------------------------------------------ formatting

// A price in its own currency. No currency is ever guessed: a missing one, or ISO 4217's "XXX"
// (the store didn't say), is shown as such.
function money(cents, currency) {
  if (!Number.isInteger(cents)) return null;
  const plain = (cents / 100).toFixed(2);
  if (typeof currency !== "string" || !/^[A-Z]{3}$/.test(currency) || currency === "XXX") {
    return plain + " (currency not stated)";
  }
  try {
    return new Intl.NumberFormat("en-US", { style: "currency", currency }).format(cents / 100);
  } catch (e) {
    return plain + " " + currency;
  }
}

function ymd(d) {
  const p = (n) => String(n).padStart(2, "0");
  return d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate());
}

function localToday() {
  return ymd(new Date());
}

function parseDate(s) {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(typeof s === "string" ? s : "");
  return m ? new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3])) : null;
}

// Whole days from today to a calendar date (negative when past), or null.
function daysAway(s) {
  const d = parseDate(s);
  const t = parseDate(localToday());
  return d && t ? Math.round((d - t) / 86400000) : null;
}

function dayText(s) {
  const d = parseDate(s);
  if (!d) return typeof s === "string" ? s : "";
  const opts = { weekday: "short", month: "short", day: "numeric" };
  if (d.getFullYear() !== new Date().getFullYear()) opts.year = "numeric";
  return d.toLocaleDateString("en-US", opts);
}

function relDays(n) {
  if (n === null) return "";
  if (n === 0) return "today";
  if (n === 1) return "tomorrow";
  if (n === -1) return "yesterday";
  return n > 0 ? "in " + n + " days" : -n + " days ago";
}

function relTime(ms) {
  if (!Number.isFinite(ms)) return "";
  const diff = ms - Date.now();
  const abs = Math.abs(diff);
  const fut = diff > 0;
  const say = (n, unit) => (fut ? "in " + n + " " + unit : n + " " + unit + " ago");
  if (abs < 60000) return fut ? "in under a minute" : "just now";
  if (abs < 3600000) return say(Math.round(abs / 60000), "min");
  if (abs < 86400000) return say(Math.round(abs / 3600000), "h");
  const d = Math.round(abs / 86400000);
  if (d < 14) return say(d, d === 1 ? "day" : "days");
  return "on " + new Date(ms).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
}

function fullTime(ms) {
  return new Date(ms).toLocaleString("en-US", { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

function carrierName(c) {
  if (typeof c === "string") return CARRIERS[c] || c;
  if (c && typeof c.other === "string" && c.other) return c.other;
  return "Carrier";
}

function serviceName(s) {
  return SERVICES[s] || s;
}

function stockText(v) {
  return v === true ? "in stock" : v === false ? "out of stock" : "stock not stated";
}

function plural(n, one, many) {
  return n + " " + (n === 1 ? one : many);
}

function slug(s) {
  return String(s).replace(/[^A-Za-z0-9_-]/g, "_");
}

// ------------------------------------------------------------------ DOM helpers (text only)

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined && text !== null) e.textContent = String(text);
  return e;
}

function pill(kind, text) {
  return el("span", "pill " + kind, text);
}

function clear(node) {
  node.replaceChildren();
  return node;
}

function errorLine(text) {
  return el("p", "error-line", text);
}

function hidden(text) {
  return el("span", "visually-hidden", text);
}

// Writes a status line only when its text changes, so a screen reader hears it once.
function say(node, text, cls) {
  if (!node) return;
  if (node.textContent !== text) node.textContent = text;
  if (cls !== undefined) {
    node.classList.remove("ok", "bad");
    if (cls) node.classList.add(cls);
  }
}

function safeUrl(u) {
  if (typeof u !== "string" || !u) return null;
  try {
    const p = new URL(u);
    return p.protocol === "https:" || p.protocol === "http:" ? p.href : null;
  } catch (e) {
    return null;
  }
}

// The one place a link to a store or carrier is made: new tab, no opener, no referrer.
function extLink(url, text, label) {
  const href = safeUrl(url);
  if (!href) return el("span", "muted", text);
  const a = el("a", "ext", text);
  a.href = href;
  a.target = "_blank";
  a.rel = "noopener noreferrer";
  if (label) a.setAttribute("aria-label", label + " (opens in a new tab)");
  else a.append(hidden(" (opens in a new tab)"));
  return a;
}

function button(text, cls, focusKey, onClick) {
  const b = el("button", cls, text);
  b.type = "button";
  if (focusKey) b.dataset.focus = focusKey;
  b.addEventListener("click", onClick);
  return b;
}

// Redraws a container while keeping open details blocks and the focused control.
function keepState(container, draw) {
  const open = new Set(Array.from(container.querySelectorAll("details[open][data-key]")).map((d) => d.dataset.key));
  const active = document.activeElement;
  const focusKey = active && container.contains(active) && active.dataset ? active.dataset.focus : null;
  draw();
  for (const d of container.querySelectorAll("details[data-key]")) if (open.has(d.dataset.key)) d.open = true;
  if (focusKey) {
    const t = container.querySelector('[data-focus="' + CSS.escape(focusKey) + '"]');
    if (t) t.focus();
  }
}

// ------------------------------------------------------------------ talking to the server

class ApiError extends Error {}

async function api(path, body, timeoutMs) {
  const ms = timeoutMs || READ_TIMEOUT_MS;
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), ms);
  const opts = body === undefined
    ? { headers: { [MARK]: "1" }, signal: ctl.signal, cache: "no-store" }
    : { method: "POST", headers: { [MARK]: "1", "Content-Type": "application/json" }, body: JSON.stringify(body), signal: ctl.signal, cache: "no-store" };
  try {
    const r = await fetch(path, opts);
    const text = await r.text();
    showBanner(null);
    let data = null;
    try {
      data = JSON.parse(text);
    } catch (e) {
      data = null;
    }
    if (!r.ok) throw new ApiError(data && typeof data.error === "string" ? data.error : "The server answered HTTP " + r.status + ".");
    if (data === null || typeof data !== "object") throw new ApiError("The answer was not JSON.");
    return data;
  } catch (e) {
    if (e instanceof ApiError) throw e;
    if (e && e.name === "AbortError") throw new ApiError("No answer after " + Math.round(ms / 1000) + " seconds.");
    showBanner("The shop-hub server at this address did not answer. What is on the page is from the last read. Running shop ui starts it again.");
    throw new ApiError("The server did not answer.");
  } finally {
    clearTimeout(timer);
  }
}

function showBanner(text) {
  const b = $("banner");
  if (!text) {
    if (!b.hidden) b.hidden = true;
    return;
  }
  say(b, text);
  b.hidden = false;
}

// The latest outcome of each read: a failed read keeps the earlier data but never hides the failure.
const reads = {};

async function read(key, path) {
  const r = reads[key] || (reads[key] = { data: null, text: null, at: 0, error: null, failedAt: 0 });
  try {
    const data = await api(path);
    r.data = data;
    r.text = JSON.stringify(data);
    r.at = Date.now();
    r.error = null;
    return { ok: true, key, data, text: r.text, at: r.at };
  } catch (e) {
    r.error = e.message;
    r.failedAt = Date.now();
    return { ok: false, key, error: e.message, data: r.data, text: r.text, at: r.at };
  }
}

// True when the view needs drawing: first time, data changed, or a read failed or recovered.
function changed(view, results) {
  const sig = results.map((r) => (r.ok ? "ok:" : "fail:") + r.key + ":" + r.text).join("|");
  if (S.sig[view] === sig) return false;
  S.sig[view] = sig;
  return true;
}

// Shows a panel's read state. Returns the data to draw (fresh, or the earlier read dimmed), or null.
function readState(view, results, what, body) {
  const failed = results.filter((r) => !r.ok);
  const note = $("stale-" + view);
  if (!failed.length) {
    S.readAt[view] = { at: Math.min(...results.map((r) => r.at)), failedAt: 0 };
    if (note) note.hidden = true;
    if (body) body.classList.remove("is-stale");
    stamp(view);
    return results.map((r) => r.data);
  }
  const reason = failed[0].error;
  const have = results.every((r) => r.data !== null);
  S.readAt[view] = { at: have ? Math.min(...results.map((r) => r.at)) : 0, failedAt: Date.now() };
  stamp(view);
  if (note) {
    say(note, have
      ? "The latest read of " + what + " failed: " + reason + " Showing the read from " + relTime(S.readAt[view].at) + "."
      : "Could not read " + what + ": " + reason);
    note.hidden = false;
  }
  if (body) body.classList.toggle("is-stale", have);
  return have ? results.map((r) => r.data) : null;
}

function stamp(view) {
  const node = $("stamp-" + view);
  const r = S.readAt[view];
  if (!node || !r) return;
  const text = r.failedAt
    ? "Latest read failed " + relTime(r.failedAt) + (r.at ? "; last good read " + relTime(r.at) : "")
    : "Read " + relTime(r.at);
  say(node, text);
  node.title = r.at ? fullTime(r.at) : "";
}

function tickStamps() {
  for (const v of TABS) stamp(v);
}

// ------------------------------------------------------------------ address and preferences

function readAddress() {
  const q = new URLSearchParams(location.search);
  const tab = q.get("tab");
  if (TABS.includes(tab)) S.tab = tab;
  const g = q.get("group");
  if (g && g.length <= 200) S.group = g;
  S.alertsAll = q.get("alerts") === "all";
  const t = q.get("theme");
  if (THEMES.includes(t)) S.theme = t;
  const z = q.get("size");
  if (SIZES.includes(z)) S.size = z;
}

function writeAddress() {
  const q = new URLSearchParams();
  if (S.tab !== "home") q.set("tab", S.tab);
  if (S.tab === "compare" && S.group) q.set("group", S.group);
  if (S.tab === "alerts" && S.alertsAll) q.set("alerts", "all");
  if (S.theme !== "system") q.set("theme", S.theme);
  if (S.size !== "normal") q.set("size", S.size);
  const s = q.toString();
  history.replaceState(null, "", s ? "?" + s : location.pathname);
}

function loadPrefs() {
  try {
    const t = localStorage.getItem("shop-hub.theme");
    if (THEMES.includes(t)) S.theme = t;
    const z = localStorage.getItem("shop-hub.size");
    if (SIZES.includes(z)) S.size = z;
  } catch (e) {
    // Storage blocked: the address still carries the choice.
  }
}

function savePrefs() {
  try {
    localStorage.setItem("shop-hub.theme", S.theme);
    localStorage.setItem("shop-hub.size", S.size);
  } catch (e) {
    // Storage blocked: the address still carries the choice.
  }
}

function applyPrefs() {
  const root = document.documentElement;
  if (S.theme === "system") delete root.dataset.theme;
  else root.dataset.theme = S.theme;
  if (S.size === "normal") delete root.dataset.size;
  else root.dataset.size = S.size;
  $("pref-theme").value = S.theme;
  $("pref-size").value = S.size;
}

// ------------------------------------------------------------------ tabs

function selectTab(name, focus) {
  if (!TABS.includes(name)) name = "home";
  S.tab = name;
  for (const t of TABS) {
    const on = t === name;
    const b = $("tab-" + t);
    b.setAttribute("aria-selected", on ? "true" : "false");
    b.tabIndex = on ? 0 : -1;
    $("panel-" + t).hidden = !on;
  }
  if (focus) $("tab-" + name).focus();
  writeAddress();
  return loadTab(name);
}

function loadTab(name) {
  const loaders = { home: loadHome, packages: loadPackages, watchlist: loadWatchlist, compare: loadCompare, deadlines: loadDeadlines, alerts: loadAlerts };
  if (S.loading[name]) return S.loading[name];
  const p = loaders[name]()
    .catch((e) => showBanner("The window failed while drawing this section: " + (e && e.message ? e.message : String(e))))
    .finally(() => {
      S.loading[name] = null;
      updateCounts();
    });
  S.loading[name] = p;
  return p;
}

// Opens a tab and moves focus to one card in it.
async function goto(tab, id) {
  await selectTab(tab, false);
  const t = $(id);
  if (t) {
    t.scrollIntoView({ block: "start" });
    t.focus({ preventScroll: true });
  }
}

function setCount(id, n, suffix) {
  const node = $(id);
  if (!node) return;
  if (!Number.isInteger(n) || n <= 0) {
    if (node.textContent) clear(node);
    return;
  }
  const want = n + suffix;
  if (node.textContent === want) return;
  clear(node);
  node.append(String(n), hidden(suffix));
}

function updateCounts() {
  const ok = (k) => (reads[k] && !reads[k].error && reads[k].data) || null;
  const ships = ok("shipments");
  if (ships) setCount("count-packages", ships.shipments.filter((v) => v.shipment.status !== "delivered").length, " on the way");
  const watch = ok("watchlist");
  if (watch) setCount("count-watchlist", watch.rows.length, " watched");
  const dl = ok("deadlines-7");
  const mail = ok("mail");
  if (dl || mail) setCount("count-deadlines", (dl ? dl.deadlines.length : 0) + (mail ? mail.open.filter((r) => r.soon).length : 0), " due this week");
  const al = ok("alerts-unseen");
  if (al) setCount("count-alerts", al.alerts.length, " unseen");
}

// ------------------------------------------------------------------ home

async function loadHome() {
  const res = await Promise.all([
    read("shipments", "/api/shipments"),
    read("orders", "/api/orders"),
    read("deadlines-7", "/api/deadlines?days=7"),
    read("alerts-unseen", "/api/alerts"),
    read("watchlist", "/api/watchlist"),
    read("mail", "/api/mail"),
  ]);
  const ok = res.every((r) => r.ok);
  S.readAt.home = ok ? { at: Math.min(...res.map((r) => r.at)), failedAt: 0 } : { at: 0, failedAt: Date.now() };
  stamp("home");
  if (!changed("home", res)) return;
  const [ships, orders, dls, alerts, watch, mail] = res;
  keepState($("home-body"), () => drawHome(ships, orders, dls, alerts, watch, mail));
}

function ordersByKey(orders) {
  const m = new Map();
  if (orders.ok) for (const o of orders.data.orders) m.set(o.key, o);
  return m;
}

function homeRow(whatNodes, actionText, onAction, focusKey) {
  const li = el("li", "home-item");
  const what = el("div", "what");
  what.append(...whatNodes);
  li.append(what);
  if (actionText) li.append(button(actionText, "linkish", focusKey, onAction));
  return li;
}

function list(items) {
  const ul = el("ul");
  ul.append(...items);
  return ul;
}

function shipTitle(v, byKey) {
  const s = v.shipment;
  const o = s.order_key ? byKey.get(s.order_key) : null;
  return o ? o.merchant + (o.order_no ? " (order " + o.order_no + ")" : "") : carrierName(s.carrier) + " " + s.tracking_no;
}

function drawHome(ships, orders, dls, alerts, watch, mail) {
  const byKey = ordersByKey(orders);
  const today = localToday();

  const todayBox = clear($("home-today"));
  if (!ships.ok) todayBox.append(errorLine("Packages could not be read: " + ships.error));
  else {
    const due = ships.data.shipments.filter((v) => {
      const s = v.shipment;
      return s.status === "out-for-delivery" || s.delivered_on === today || (s.eta === today && s.status !== "delivered");
    });
    if (!due.length) todayBox.append(el("p", "empty", "Nothing arriving today."));
    else todayBox.append(list(due.map((v) => {
      const s = v.shipment;
      const status = s.delivered_on === today ? "Delivered today" : SHIP_TEXT[s.status] || "Expected today";
      return homeRow([el("strong", null, shipTitle(v, byKey)), el("div", "muted small", carrierName(s.carrier) + " · " + status)],
        "Show", () => goto("packages", "ship-" + s.id), "home-ship-" + s.id);
    })));
  }

  const probBox = clear($("home-problems"));
  const problems = [];
  if (!ships.ok) probBox.append(errorLine("Packages could not be read: " + ships.error));
  else for (const v of ships.data.shipments) {
    const s = v.shipment;
    if (s.status !== "exception" && s.status !== "return-to-sender") continue;
    problems.push(homeRow([
      pill("bad", SHIP_TEXT[s.status]), " ", el("strong", null, shipTitle(v, byKey)),
      el("div", "small", s.last_event || "The carrier reports a problem."),
    ], "Show", () => goto("packages", "ship-" + s.id), "home-prob-" + s.id));
  }
  if (!watch.ok) probBox.append(errorLine("The watchlist could not be read: " + watch.error));
  else for (const r of watch.data.rows) {
    if (!r.stopped && !r.history_error) continue;
    problems.push(homeRow([
      pill("bad", r.stopped ? "Check stopped" : "History unreadable"), " ", el("strong", null, r.item.title),
      el("div", "small", r.stopped || r.history_error),
    ], "Show", () => goto("watchlist", "watch-" + r.item.id), "home-watch-" + r.item.id));
  }
  if (problems.length) probBox.append(list(problems));
  else if (ships.ok && watch.ok) probBox.append(el("p", "empty", "No package or price-check problems."));

  const closeBox = clear($("home-closing"));
  if (!dls.ok) closeBox.append(errorLine("Deadlines from orders could not be read: " + dls.error));
  if (!mail.ok) closeBox.append(errorLine("Deadlines from email could not be read: " + mail.error));
  const soon = [];
  for (const r of mail.ok ? mail.data.open.filter((x) => x.soon) : []) {
    const day = r.deadline ? dayText(r.deadline) + " (" + relDays(daysAway(r.deadline)) + ")" : "Email of " + dayText(r.event_date);
    const nodes = [el("strong", null, r.text), el("div", "small", day)];
    if (r.estimated) nodes.push(pill("est", "Estimated"));
    soon.push([r.deadline || r.event_date, homeRow(nodes, "Show", () => goto("deadlines", "mail-" + r.id), "home-mail-" + r.id)]);
  }
  for (const d of dls.ok ? dls.data.deadlines : []) {
    const o = d.order_key ? byKey.get(d.order_key) : null;
    const nodes = [el("strong", null, d.what), el("div", "small", (DEADLINE_KIND[d.kind] || "Deadline") + " closes " + dayText(d.due_on) + " (" + relDays(daysAway(d.due_on)) + ")" + (o ? " · " + o.merchant : ""))];
    if (d.estimated) nodes.push(pill("est", "Estimated"));
    soon.push([d.due_on, homeRow(nodes, "Show", () => goto("deadlines", "dl-" + d.id), "home-dl-" + d.id)]);
  }
  soon.sort((a, b) => a[0].localeCompare(b[0]));
  if (soon.length) closeBox.append(list(soon.map((x) => x[1])));
  else if (dls.ok && mail.ok) closeBox.append(el("p", "empty", "Nothing is due in the next 7 days."));

  const priceBox = clear($("home-prices"));
  if (!alerts.ok) priceBox.append(errorLine("Alerts could not be read: " + alerts.error));
  else {
    const price = alerts.data.alerts.filter((a) => PRICE_ALERTS.includes(a.kind));
    if (!price.length) priceBox.append(el("p", "empty", "No unseen price alerts."));
    else priceBox.append(list(price.map((a) => {
      const nodes = [el("strong", null, a.title), el("div", "muted small", relTime(a.at))];
      const href = safeUrl(a.url);
      if (href) nodes.push(extLink(href, "Open the page"));
      return homeRow(nodes, "Mark seen", () => markSeen(a.id), "home-alert-" + a.id);
    })));
  }

  const parts = [];
  if (ships.ok) {
    const all = ships.data.shipments;
    parts.push(plural(all.length, "tracking number", "tracking numbers") + ", " + all.filter((v) => v.shipment.status !== "delivered").length + " on the way.");
  }
  if (watch.ok) parts.push(plural(watch.data.rows.length, "item", "items") + " watched.");
  if (alerts.ok) parts.push(plural(alerts.data.alerts.length, "unseen alert", "unseen alerts") + ".");
  if (!orders.ok) parts.push("Orders could not be read (" + orders.error + ")" + (ships.ok ? ", so packages show tracking numbers instead of store names." : "."));
  say($("home-summary"), parts.join(" "));
}

// ------------------------------------------------------------------ packages

async function loadPackages() {
  const res = await Promise.all([read("shipments", "/api/shipments"), read("orders", "/api/orders"), read("keys", "/api/keys")]);
  const [ships, orders, keys] = res;
  drawKeys(keys);
  const body = $("packages-list");
  const data = readState("packages", [ships, orders], "packages", body);
  if (!data) {
    clear(body);
    say($("packages-count"), "");
    S.sig.packages = null;
    return;
  }
  if (!changed("packages", [ships, orders])) return;
  keepState(body, () => drawPackages(data[0].shipments, data[1].orders));
  fillOrderPicker(data[1].orders);
}

function drawKeys(keys) {
  if (!keys.ok) {
    say($("keys-line"), "Key status could not be read: " + keys.error);
    say($("foot-keys"), "Key status could not be read: " + keys.error);
    return;
  }
  const all = keys.data.keys;
  const names = (list) => list.map((k) => serviceName(k.service)).join(", ") || "none";
  const carriers = all.filter((k) => CARRIER_SERVICES.includes(k.service));
  say($("keys-line"), carriers.length
    ? "Live carrier status needs that carrier's key. Key set: " + names(carriers.filter((k) => k.configured)) + ". No key: " + names(carriers.filter((k) => !k.configured)) + " (shown from the order emails, with the carrier's own tracking link)."
    : "");
  say($("foot-keys"), "Keys set: " + names(all.filter((k) => k.configured)) + ". No key: " + names(all.filter((k) => !k.configured)) + ". Key values are never shown.");
}

function fillOrderPicker(orders) {
  const sel = $("track-order");
  const keep = sel.value;
  clear(sel);
  sel.append(new Option("Not linked to an order", ""));
  for (const o of orders) {
    const label = [o.merchant, o.order_no ? "order " + o.order_no : null, o.ordered_on ? dayText(o.ordered_on) : null].filter(Boolean).join(" · ");
    sel.append(new Option(label, o.key));
  }
  sel.value = Array.from(sel.options).some((o) => o.value === keep) ? keep : "";
}

function drawPackages(ships, orders) {
  const box = clear($("packages-list"));
  const known = new Set(orders.map((o) => o.key));
  const byOrder = new Map();
  const loose = [];
  for (const v of ships) {
    const k = v.shipment.order_key;
    if (k && known.has(k)) {
      if (!byOrder.has(k)) byOrder.set(k, []);
      byOrder.get(k).push(v);
    } else loose.push(v);
  }
  const cards = orders.map((o) => ({ order: o, ships: byOrder.get(o.key) || [] })).concat(loose.map((v) => ({ order: null, ships: [v] })));
  const prio = (c) => (c.ships.length ? Math.min(...c.ships.map((v) => SHIP_PRIO[v.shipment.status] ?? 4)) : 5);
  const date = (c) => (c.order && c.order.ordered_on) || "";
  cards.sort((a, b) => prio(a) - prio(b) || date(b).localeCompare(date(a)));
  for (const c of cards) box.append(packageCard(c));
  const onWay = ships.filter((v) => v.shipment.status !== "delivered").length;
  say($("packages-count"), plural(ships.length, "tracking number", "tracking numbers") + ", " + onWay + " on the way · " + plural(orders.length, "order", "orders") + ".");
  if (!cards.length) box.append(el("p", "empty", "No packages and no orders. Add a tracking number above, or ingest orders with: shop orders ingest orders.json"));
}

function packageCard(c) {
  const art = el("article", "card pkg");
  art.tabIndex = -1;
  const head = el("div", "pkg-head");
  if (c.order) {
    const o = c.order;
    art.id = "order-" + slug(o.key);
    head.append(el("h3", null, o.merchant));
    const meta = [o.order_no ? "Order " + o.order_no : null, o.ordered_on ? "Ordered " + dayText(o.ordered_on) : null, money(o.total_cents, o.currency)].filter(Boolean);
    head.append(el("p", "muted small", meta.join(" · ")));
    art.append(head);
    if (o.items && o.items.length) {
      const ul = el("ul", "pkg-items small");
      for (const it of o.items) ul.append(el("li", null, it.title + (it.qty > 1 ? " × " + it.qty : "")));
      art.append(ul);
    }
  } else {
    const s = c.ships[0].shipment;
    art.id = "loose-" + s.id;
    head.append(el("h3", null, carrierName(s.carrier) + " " + s.tracking_no));
    head.append(el("p", "muted small", "Not linked to an order"));
    art.append(head);
  }
  for (const v of c.ships) art.append(shipBlock(v));
  if (!c.ships.length) art.append(el("p", "muted ship", "No tracking number for this order."));
  return art;
}

function etaText(s) {
  if (s.status === "delivered" || s.delivered_on) {
    return s.delivered_on ? "Delivered " + dayText(s.delivered_on) + " (" + relDays(daysAway(s.delivered_on)) + ")" : "Delivered";
  }
  if (!s.eta) return "No delivery date given";
  const n = daysAway(s.eta);
  if (n === 0) return "Expected today";
  if (n === 1) return "Expected tomorrow";
  if (n !== null && n < 0) return "Was expected " + dayText(s.eta) + " (" + relDays(n) + ")";
  return "Expected " + dayText(s.eta);
}

function stepReached(s, events) {
  const idx = { "label-created": 0, "in-transit": 1, "out-for-delivery": 2, "delivered": 3 };
  if (s.status in idx) return idx[s.status];
  let best = -1;
  for (const e of events || []) if (e.status in idx) best = Math.max(best, idx[e.status]);
  return best;
}

function progress(s, events) {
  const reached = stepReached(s, events);
  const problem = s.status === "exception" || s.status === "return-to-sender";
  const ol = el("ol", "steps" + (problem ? " problem" : ""));
  ol.setAttribute("aria-label", "Delivery progress");
  STEPS.forEach(([, label], i) => {
    const li = el("li", i <= reached ? "done" : "todo");
    const dot = el("span", "dot");
    dot.setAttribute("aria-hidden", "true");
    li.append(dot, label);
    if (i === reached) {
      li.setAttribute("aria-current", "step");
      li.append(hidden(problem ? " (latest step; then a problem)" : " (latest step)"));
    } else if (i < reached) li.append(hidden(" (done)"));
    else li.append(hidden(" (not reached)"));
    ol.append(li);
  });
  return ol;
}

function shipBlock(v) {
  const s = v.shipment;
  const events = Array.isArray(v.events) ? v.events : [];
  const div = el("div", "ship");
  div.id = "ship-" + s.id;
  div.tabIndex = -1;
  const line = el("p", "ship-status");
  if (s.status === "exception" || s.status === "return-to-sender") line.append(pill("bad", SHIP_TEXT[s.status]));
  else line.append(el("strong", null, SHIP_TEXT[s.status] || "Status not known"));
  line.append(el("span", "muted", etaText(s)));
  div.append(line, progress(s, events));
  const meta = el("p", "small");
  meta.append(carrierName(s.carrier) + " " + s.tracking_no + " · ");
  meta.append(extLink(s.link, "Track on " + carrierName(s.carrier), "Track " + s.tracking_no + " on " + carrierName(s.carrier)));
  div.append(meta);
  if (s.last_event) {
    const e0 = events[0];
    const extra = e0 ? [e0.location, relTime(e0.at)].filter(Boolean).join(", ") : "";
    div.append(el("p", "small", "Last event: " + s.last_event + (extra ? " (" + extra + ")" : "")));
  }
  div.append(el("p", "muted small", s.last_checked_at ? "Status read " + relTime(s.last_checked_at) + "." : "Status not read from the carrier; shown from the order emails."));
  if (events.length) {
    const d = el("details");
    d.dataset.key = "events-" + s.id;
    d.append(el("summary", null, "All events (" + events.length + ")"));
    const ol = el("ol", "events small");
    for (const e of events) {
      const li = el("li");
      li.append(el("span", null, e.description), " ", el("span", "when", [e.location, fullTime(e.at)].filter(Boolean).join(" · ")));
      ol.append(li);
    }
    d.append(ol);
    div.append(d);
  }
  return div;
}

async function addTracking(ev) {
  ev.preventDefault();
  const out = $("track-result");
  const number = $("track-number").value.trim();
  if (!number) {
    say(out, "The tracking number is empty.", "bad");
    $("track-number").focus();
    return;
  }
  const btn = $("track-add");
  btn.disabled = true;
  say(out, "Adding…", "");
  try {
    const r = await api("/api/track/add", { number, order_key: $("track-order").value || null }, ACTION_TIMEOUT_MS);
    const a = r.added;
    clear(out);
    out.className = "result ok";
    out.append("Added " + carrierName(a.carrier) + " " + a.tracking_no + ". ", extLink(a.link, "Track on " + carrierName(a.carrier)));
    $("track-number").value = "";
    await loadPackages();
  } catch (e) {
    say(out, e.message, "bad");
  } finally {
    btn.disabled = false;
    $("track-number").focus();
  }
}

// ------------------------------------------------------------------ watchlist

async function loadWatchlist() {
  const w = await read("watchlist", "/api/watchlist");
  const body = $("watch-list");
  const data = readState("watchlist", [w], "the watchlist", body);
  if (!data) {
    clear(body);
    say($("watch-count"), "");
    S.sig.watchlist = null;
    return;
  }
  if (!changed("watchlist", [w])) return;
  const rows = data[0].rows;
  keepState(body, () => {
    clear(body);
    for (const r of rows) body.append(watchCard(r));
    if (!rows.length) body.append(el("p", "empty", "Nothing watched. Add a product page above, or run: shop watch add <url>"));
  });
  const atTarget = rows.filter((r) => r.latest && Number.isInteger(r.latest.price_cents) && Number.isInteger(r.item.target_cents) && r.latest.price_cents <= r.item.target_cents).length;
  const stopped = rows.filter((r) => r.stopped).length;
  say($("watch-count"), plural(rows.length, "item", "items") + " watched" + (atTarget ? ", " + atTarget + " at or below target" : "") + (stopped ? ", " + stopped + " with checks stopped" : "") + ".");
}

function watchCard(r) {
  const it = r.item;
  const last = r.latest;
  // The item's currency is its latest read's; before the first read it isn't known, and it is
  // never guessed.
  const cur = last ? last.currency : null;
  const art = el("article", "card watch");
  art.id = "watch-" + it.id;
  art.tabIndex = -1;
  const h = el("h3");
  h.append(extLink(it.url, it.title));
  art.append(h, el("p", "muted small", [it.store_host, it.variant].filter(Boolean).join(" · ")));

  const pl = el("div", "price-line");
  const price = last && Number.isInteger(last.price_cents) ? last.price_cents : null;
  if (price !== null) {
    pl.append(el("span", "price", money(price, cur)));
    if (Number.isInteger(last.compare_at_cents) && last.compare_at_cents > price) {
      const was = el("span", "was");
      was.append(hidden("was "), money(last.compare_at_cents, cur));
      pl.append(was);
    }
    if (Number.isInteger(it.target_cents) && price <= it.target_cents) pl.append(pill("ok", "At or below target"));
  } else if (last) pl.append(el("span", "muted", "The last read showed no price."));
  else pl.append(el("span", "muted", "No reads so far."));
  art.append(pl);

  const facts = el("p", "small");
  const target = !Number.isInteger(it.target_cents) ? "No target"
    : last ? "Target " + money(it.target_cents, cur)
    : "Target " + (it.target_cents / 100).toFixed(2) + " in the store's currency";
  facts.append(target, " · ");
  if (last && last.in_stock === false) facts.append(pill("warn", "Out of stock"));
  else facts.append(last ? (last.in_stock ? "In stock" : "Stock not stated") : "Stock not known");
  art.append(facts);

  art.append(sparkline(r.history, it.target_cents, cur));
  if (r.history_error) art.append(errorLine("Price history could not be read: " + r.history_error));

  if (r.stopped) {
    const box = el("div", "stop-box small");
    box.setAttribute("role", "note");
    box.append(el("strong", null, "Checks stopped. "), r.stopped + " ", extLink(it.url, "Open the page"));
    art.append(box);
  }

  const when = [];
  when.push(last ? "Last read " + relTime(last.at) : "Never read");
  if (!r.stopped && Number.isFinite(it.next_check_at)) when.push("next check " + relTime(it.next_check_at));
  when.push("every " + it.check_every_hours + " h");
  art.append(el("p", "muted small", when.join(" · ")));

  const note = S.notes[it.id];
  const result = el("p", "result" + (note && note.cls ? " " + note.cls : ""), note ? note.text : "");
  result.setAttribute("role", "status");
  result.id = "note-" + it.id;

  const actions = el("div", "actions");
  const check = button("Check now", "secondary", "check-" + it.id, () => checkNow(it, check));
  const stop = button("Stop watching", "quiet", "stop-" + it.id, () => stopWatch(it, stop));
  actions.append(check, stop);
  art.append(actions, result);

  const d = el("details");
  d.dataset.key = "watch-" + it.id;
  d.append(el("summary", null, "Details"));
  const dl = el("dl", "facts");
  const fact = (k, v) => {
    if (v === null || v === undefined || v === "") return;
    dl.append(el("dt", null, k));
    const dd = el("dd");
    dd.append(v);
    dl.append(dd);
  };
  fact("Read from", last ? READ_SOURCE[last.source] || last.source : null);
  fact("Watching since", Number.isFinite(it.added_at) ? new Date(it.added_at).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" }) : null);
  fact("Reads stored", Number.isInteger(r.history_total) ? String(r.history_total) : null);
  const prices = (r.history || []).map((p) => p.price_cents).filter(Number.isInteger);
  if (prices.length) {
    fact("Lowest read", money(Math.min(...prices), cur));
    fact("Highest read", money(Math.max(...prices), cur));
  }
  fact("Back-in-stock alert", it.alert_on_restock ? "On" : "Off");
  fact("Page", extLink(it.url, it.url));
  fact("Notes", it.notes || null);
  d.append(dl);
  art.append(d);
  return art;
}

const SVG_NS = "http://www.w3.org/2000/svg";

function svgEl(tag, attrs) {
  const e = document.createElementNS(SVG_NS, tag);
  for (const k of Object.keys(attrs)) e.setAttribute(k, String(attrs[k]));
  return e;
}

// A step line of the price over time (a price holds until the next read), with the target dashed.
function sparkline(points, target, cur) {
  const pts = (points || []).filter((p) => Number.isInteger(p.price_cents) && Number.isFinite(p.at));
  const wrap = el("div", "spark-wrap");
  if (pts.length < 2) {
    wrap.append(el("p", "muted small", pts.length === 1 ? "One price read, so no history line." : "No price history."));
    return wrap;
  }
  const W = 300, H = 52, PAD = 4;
  const prices = pts.map((p) => p.price_cents);
  const lo = Math.min(...prices), hi = Math.max(...prices);
  const range = Number.isInteger(target) ? [lo, hi, target] : [lo, hi];
  const yLo = Math.min(...range), yHi = Math.max(...range);
  const span = yHi - yLo || 1;
  const t0 = pts[0].at, t1 = pts[pts.length - 1].at, tspan = t1 - t0 || 1;
  const x = (t) => PAD + ((t - t0) / tspan) * (W - 2 * PAD);
  const y = (c) => PAD + (1 - (c - yLo) / span) * (H - 2 * PAD);
  const coords = [];
  pts.forEach((p, i) => {
    if (i > 0) coords.push([x(p.at), y(pts[i - 1].price_cents)]);
    coords.push([x(p.at), y(p.price_cents)]);
  });
  const line = coords.map(([a, b]) => a.toFixed(1) + "," + b.toFixed(1)).join(" ");
  const first = new Date(t0).toLocaleDateString("en-US", { month: "short", day: "numeric" });
  const label = "Price history, " + pts.length + " reads since " + first + ": started at " + money(prices[0], cur) + ", now " + money(prices[prices.length - 1], cur) +
    "; lowest " + money(lo, cur) + ", highest " + money(hi, cur) + (Number.isInteger(target) ? "; target " + money(target, cur) : "") + ".";
  const svg = svgEl("svg", { viewBox: "0 0 " + W + " " + H, preserveAspectRatio: "none", class: "spark", role: "img", "aria-label": label, focusable: "false" });
  svg.append(svgEl("polygon", { class: "area", points: line + " " + x(t1).toFixed(1) + "," + H + " " + x(t0).toFixed(1) + "," + H }));
  if (Number.isInteger(target)) svg.append(svgEl("line", { class: "target", x1: 0, x2: W, y1: y(target).toFixed(1), y2: y(target).toFixed(1) }));
  svg.append(svgEl("polyline", { class: "line", points: line }));
  const legend = el("p", "legend");
  legend.setAttribute("aria-hidden", "true");
  legend.append(el("span", null, "Low " + money(lo, cur)), el("span", null, "High " + money(hi, cur)), el("span", null, pts.length + " reads since " + first));
  if (Number.isInteger(target)) legend.append(el("span", "tkey", "Target"));
  wrap.append(svg, legend);
  return wrap;
}

async function checkNow(item, btn) {
  btn.disabled = true;
  btn.textContent = "Checking…";
  const note = $("note-" + item.id);
  S.notes[item.id] = { cls: "", text: "Reading the page. A store that asks to wait can take up to 2 minutes." };
  say(note, S.notes[item.id].text, "");
  try {
    const r = await api("/api/watch/check", { id: item.id }, CHECK_TIMEOUT_MS);
    const at = new Date().toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
    if (r.result === "snapshot" && r.snapshot) {
      const s = r.snapshot;
      S.notes[item.id] = { cls: "ok", text: "Read at " + at + ": " + (money(s.price_cents, s.currency) || "no price shown") + ", " + stockText(s.in_stock) + "." };
    } else if (r.result === "stopped") {
      S.notes[item.id] = { cls: "bad", text: "Check stopped at " + at + ": " + r.message };
    } else {
      S.notes[item.id] = { cls: "bad", text: "The answer to the check was not understood." };
    }
  } catch (e) {
    S.notes[item.id] = { cls: "bad", text: "Check failed: " + e.message };
  }
  btn.disabled = false;
  btn.textContent = "Check now";
  say(note, S.notes[item.id].text, S.notes[item.id].cls);
  S.sig.watchlist = null;
  await loadWatchlist();
  // The button lost focus while disabled; put it back on the redrawn one.
  refocus("check-" + item.id);
}

function refocus(key) {
  const t = document.querySelector('[data-focus="' + CSS.escape(key) + '"]');
  if (t) t.focus();
}

async function stopWatch(item, btn) {
  if (S.confirmStop !== item.id) {
    S.confirmStop = item.id;
    btn.textContent = "Confirm: stop watching";
    btn.classList.add("danger");
    setTimeout(() => {
      if (S.confirmStop === item.id && btn.isConnected) {
        S.confirmStop = null;
        btn.textContent = "Stop watching";
        btn.classList.remove("danger");
      }
    }, 6000);
    return;
  }
  S.confirmStop = null;
  btn.disabled = true;
  try {
    await api("/api/watch/stop", { id: item.id }, ACTION_TIMEOUT_MS);
    delete S.notes[item.id];
    say($("watch-result"), "");
    await loadWatchlist();
    const count = $("watch-count");
    say(count, "Stopped watching " + item.title + ". " + count.textContent);
    count.tabIndex = -1;
    count.focus();
  } catch (e) {
    btn.disabled = false;
    btn.focus();
    S.notes[item.id] = { cls: "bad", text: "Could not stop watching: " + e.message };
    say($("note-" + item.id), S.notes[item.id].text, "bad");
  }
}

async function addWatch(ev) {
  ev.preventDefault();
  const out = $("watch-result");
  const url = $("watch-url").value.trim();
  if (!url) {
    say(out, "The product page address is empty.", "bad");
    $("watch-url").focus();
    return;
  }
  const body = {
    url,
    variant: $("watch-variant").value.trim() || null,
    target: $("watch-target").value.trim() || null,
    every_hours: Number($("watch-every").value),
  };
  const btn = $("watch-add");
  btn.disabled = true;
  try {
    const r = await api("/api/watch/add", body, ACTION_TIMEOUT_MS);
    const it = r.item;
    say(out, "Watching " + it.title + "." + (Number.isFinite(it.next_check_at) ? " First check " + relTime(it.next_check_at) + "." : ""), "ok");
    $("watch-form").reset();
    S.sig.watchlist = null;
    await loadWatchlist();
  } catch (e) {
    say(out, e.message, "bad");
  } finally {
    btn.disabled = false;
    $("watch-url").focus();
  }
}

async function findProducts(ev) {
  ev.preventDefault();
  const q = $("find-q").value.trim();
  const st = $("find-status");
  const ul = clear($("find-results"));
  if (!q) {
    say(st, "The search is empty.", "bad");
    return;
  }
  const btn = $("find-go");
  btn.disabled = true;
  say(st, "Searching the catalog…", "");
  try {
    const r = await api("/api/find", { query: q }, ACTION_TIMEOUT_MS);
    const n = r.results.length;
    say(st, n ? plural(n, "result", "results") + " for “" + r.query + "”. Shown live for 10 minutes, not saved." : "No results for “" + r.query + "”. Every word has to appear in the product or store name.", "");
    for (const h of r.results) ul.append(findItem(h));
    dropExpiredFinds();
  } catch (e) {
    say(st, "Search failed: " + e.message, "bad");
  } finally {
    btn.disabled = false;
    $("find-q").focus();
  }
}

function clearFind() {
  $("find-q").value = "";
  clear($("find-results"));
  dropExpiredFinds();
  say($("find-status"), "", "");
}

// Shopify's catalog terms: a catalog result is shown live and never kept past its live_until_ms
// (10 minutes after the search). Each row carries that time; at it, the row is removed. A row
// without one is not shown at all.
let findTimer = null;

function dropExpiredFinds() {
  if (findTimer !== null) {
    clearTimeout(findTimer);
    findTimer = null;
  }
  const ul = $("find-results");
  const now = Date.now();
  let dropped = 0;
  let next = Infinity;
  for (const li of Array.from(ul.children)) {
    const until = Number(li.dataset.liveUntil);
    if (until > now) next = Math.min(next, until);
    else {
      li.remove();
      dropped++;
    }
  }
  if (dropped) {
    say($("find-status"), ul.children.length
      ? "Removed " + plural(dropped, "result", "results") + " older than 10 minutes (Shopify's catalog terms). Search again for current prices."
      : "The results were removed after 10 minutes (Shopify's catalog terms). Search again for current prices.", "");
  }
  if (next !== Infinity) findTimer = setTimeout(dropExpiredFinds, Math.min(next - now + 50, 2147483647));
}

function findItem(h) {
  const p = h.product;
  const li = el("li");
  li.dataset.liveUntil = Number.isInteger(p.live_until_ms) ? String(p.live_until_ms) : "0";
  const what = el("div", "what");
  what.append(el("strong", null, p.title));
  what.append(el("div", "muted small", [h.store_name, p.variant, money(p.price_cents, p.currency), stockText(p.in_stock)].filter(Boolean).join(" · ")));
  const acts = el("div", "actions");
  acts.append(extLink(p.url, "Open", "Open " + p.title + " at " + h.store_name));
  acts.append(button("Watch this page", "secondary", null, () => {
    $("watch-box").open = true;
    $("watch-url").value = p.url;
    $("watch-variant").value = p.variant || "";
    say($("watch-result"), "");
    $("watch-target").focus();
  }));
  li.append(what, acts);
  return li;
}

// ------------------------------------------------------------------ compare

async function loadCompare() {
  const g = await read("groups", "/api/offer-groups");
  const table = $("compare-table");
  if (!g.ok && !g.data) {
    readState("compare", [g], "the comparison groups", table);
    table.hidden = true;
    say($("compare-count"), "");
    S.sig.compare = null;
    return;
  }
  const groups = g.data.groups;
  fillGroupPicker(groups);
  if (!groups.length) {
    readState("compare", [g], "the comparison groups", table);
    table.hidden = true;
    say($("compare-count"), "No offers. Import a research file with: shop offers import offers.json");
    return;
  }
  const o = await read("offers:" + S.group, "/api/offers?group=" + encodeURIComponent(S.group));
  const data = readState("compare", [g, o], "the offers", table);
  if (!data) {
    for (const tb of table.querySelectorAll("tbody")) tb.remove();
    table.hidden = true;
    say($("compare-count"), "");
    S.sig.compare = null;
    return;
  }
  if (!changed("compare", [g, o])) return;
  const title = (groups.find((x) => x.group === S.group) || {}).title || S.group;
  drawOffers(data[1].offers, title);
}

function fillGroupPicker(groups) {
  const sel = $("group-pick");
  // A group from the address that no longer exists is dropped, never shown as an empty table.
  if (!groups.some((x) => x.group === S.group)) {
    S.group = groups.length ? groups[0].group : "";
    if (S.tab === "compare") writeAddress();
  }
  const want = groups.map((x) => x.group + "\u0000" + x.title + "\u0000" + x.offers).join("|");
  if (sel.dataset.sig !== want) {
    clear(sel);
    for (const x of groups) sel.append(new Option(x.title + " (" + plural(x.offers, "offer", "offers") + ")", x.group));
    sel.dataset.sig = want;
  }
  sel.value = S.group;
}

const OFFER_COLS = ["Rank", "Store", "Listing", "Price", "Code", "Member price", "Shipping", "Total", "Stock", "Returns", "Seller", "Link"];

function drawOffers(offers, title) {
  const table = $("compare-table");
  for (const tb of table.querySelectorAll("tbody")) tb.remove();
  table.hidden = !offers.length;
  offers.forEach((r, i) => {
    const o = r.offer;
    const cur = o.currency;
    const tb = document.createElement("tbody");
    if (i === 0) tb.className = "best";
    const tr = el("tr", "main");
    const cell = (col, content, cls) => {
      const td = el("td", cls || null);
      td.dataset.label = OFFER_COLS[col];
      if (Array.isArray(content)) td.append(...content);
      else td.append(content);
      tr.append(td);
      return td;
    };
    cell(0, String(i + 1), "rank");
    cell(1, [el("strong", null, o.store_name), el("div", "muted small", o.store_host)]);
    cell(2, o.listing || "Not stated");
    cell(3, money(o.price_cents, cur), "num");
    cell(4, o.code ? o.code + (Number.isInteger(o.code_pct_off) ? ", " + o.code_pct_off + "% off" : "") : "None shown");
    cell(5, Number.isInteger(o.member_price_cents) ? money(o.member_price_cents, cur) + " (needs an account)" : "None");
    let ship = o.shipping_cents === null || o.shipping_cents === undefined ? "Not stated" : o.shipping_cents === 0 ? "Free" : money(o.shipping_cents, cur);
    if (Number.isInteger(o.free_shipping_over_cents)) ship += " (free over " + money(o.free_shipping_over_cents, cur) + ")";
    cell(6, ship);
    const total = [el("span", "total", money(r.total_cents, cur) + (r.plus_shipping ? " + shipping" : ""))];
    if (i === 0) total.push(" ", pill("ok", r.plus_shipping ? "Lowest before shipping" : "Lowest total"));
    cell(7, total);
    cell(8, o.in_stock === false ? pill("warn", "Out of stock") : o.in_stock === true ? "In stock" : "Not stated");
    let ret = "Not stated";
    if (Number.isInteger(o.return_days)) ret = o.return_note || o.return_days + " days " + (o.return_from_delivery ? "from delivery" : "from the order");
    cell(9, ret);
    cell(10, o.authorized === "doubtful" ? pill("bad", AUTH.doubtful) : AUTH[o.authorized] || "Not confirmed");
    cell(11, extLink(o.url, "Open", "Open " + o.store_name + "'s page"), "num");
    const rr = el("tr", "reasons");
    const td = el("td");
    td.colSpan = OFFER_COLS.length;
    const ul = el("ul");
    for (const reason of r.reasons || []) ul.append(el("li", null, reason));
    if (o.notes) ul.append(el("li", null, o.notes));
    ul.append(el("li", null, "Seen " + relTime(o.seen_at) + "."));
    td.append(hidden("Reasons for rank " + (i + 1) + ": "), ul);
    rr.append(td);
    tb.append(tr, rr);
    table.append(tb);
  });
  say($("compare-count"), offers.length ? plural(offers.length, "offer", "offers") + " for " + title + ", best total first." : "No offers in this group.");
}

// ------------------------------------------------------------------ deadlines

const DEADLINE_GROUPS = ["Now", "This week", "Older, still open", "This month", "Return window not known", "Later", "Date passed"];

// The heading an order's deadline goes under; an email row brings its own.
function deadlineGroup(d) {
  const n = daysAway(d.due_on);
  if (n === null || n <= 1) return "Now";
  return n <= 7 ? "This week" : n <= 31 ? "This month" : "Later";
}

async function loadDeadlines() {
  const res = await Promise.all([read("deadlines-all", "/api/deadlines?days=3650"), read("orders", "/api/orders"), read("mail", "/api/mail")]);
  const body = $("deadlines-list");
  // Each list has its own note, so one that cannot be read never hides the other. Orders only add store names.
  const fromMail = readState("mail", [res[2]], "the deadlines from email", null);
  const fromOrders = readState("deadlines", [res[0]], "the deadlines from orders", body);
  if (!changed("deadlines", res)) return;
  const byKey = ordersByKey(res[1]);
  const open = [];
  for (const r of fromMail ? fromMail[0].open : []) open.push({ group: r.group, due: r.deadline, node: () => mailRow(r) });
  for (const d of fromOrders ? fromOrders[0].deadlines : []) open.push({ group: deadlineGroup(d), due: d.due_on, node: () => deadlineRow(d, byKey) });
  const away = fromMail ? fromMail[0].away : [];
  keepState(body, () => {
    clear(body);
    for (const g of DEADLINE_GROUPS) {
      const rows = open.filter((x) => x.group === g).sort((a, b) => (a.due || "9999").localeCompare(b.due || "9999"));
      if (!rows.length) continue;
      const ul = el("ul", "rows");
      ul.append(...rows.map((x) => x.node()));
      body.append(el("h3", null, g), ul);
    }
    if (!open.length && fromMail && fromOrders) body.append(el("p", "empty", "Nothing is due."));
    if (away.length) {
      const d = el("details");
      d.dataset.key = "mail-away";
      d.append(el("summary", null, "Closed and put away (" + away.length + ")"));
      const ul = el("ul", "rows");
      for (const r of away) ul.append(mailRow(r));
      d.append(ul);
      body.append(d);
    }
  });
  say($("deadlines-count"), fromMail || fromOrders ? plural(open.length, "open deadline", "open deadlines") + "." + (res[1].ok ? "" : " Orders could not be read (" + res[1].error + "), so store names are missing.") : "");
}

// After a change: draw the list again, and the tab's count with it.
async function deadlinesChanged(said) {
  await Promise.all([loadDeadlines(), read("deadlines-7", "/api/deadlines?days=7")]);
  updateCounts();
  const c = $("deadlines-count");
  say(c, said + ". " + c.textContent);
  c.focus();
}

function mailRow(r) {
  const li = el("li");
  li.id = "mail-" + r.id;
  li.tabIndex = -1;
  const when = el("div", "when");
  if (r.deadline) when.append(el("strong", null, dayText(r.deadline)), el("span", "muted small", relDays(daysAway(r.deadline))));
  else when.append(el("strong", null, "No date"), el("span", "muted small", "Email of " + dayText(r.event_date)));
  const what = el("div", "what");
  what.append(el("div", null, r.text));
  if (r.estimated) what.append(pill("est", "Estimated"));
  if (r.away) what.append(el("div", "muted small", r.away[0].toUpperCase() + r.away.slice(1)));
  if (r.note) what.append(el("div", "muted small", r.note));
  if (safeUrl(r.link)) what.append(extLink(r.link, "Open the email", "Open the email: " + r.text));
  li.append(when, what);
  const act = (text, change, said, cls) => {
    const b = button(text, cls || "secondary", "mail-" + change.action + "-" + r.id, () => mailChange(b, r, change, said));
    b.setAttribute("aria-label", text + ": " + r.text);
    return b;
  };
  if (r.away) {
    if (r.reopen) li.append(act("Open again", { action: "reopen" }, "Open again"));
    return li;
  }
  const hide = el("details", "mail-hide");
  hide.dataset.key = "mail-hide-" + r.id;
  const day = el("input");
  day.type = "date";
  day.min = localToday();
  if (r.deadline && r.deadline >= day.min) day.max = r.deadline;
  day.setAttribute("aria-label", "Hide until: " + r.text);
  const go = button("Hide", "secondary", "mail-snooze-" + r.id, () => {
    if (!day.value) return say($("deadlines-count"), "No day is picked.");
    return mailChange(go, r, { action: "snooze", until: day.value }, "Hidden until " + dayText(day.value));
  });
  hide.append(el("summary", null, "Hide until"), day, " ", go);
  li.append(act("Done", { action: "done" }, "Marked done"), act("Dismiss", { action: "dismiss" }, "Dismissed", "linkish"), hide);
  return li;
}

async function mailChange(b, r, change, said) {
  b.disabled = true;
  try {
    await api("/api/mail/change", Object.assign({ id: r.id }, change), ACTION_TIMEOUT_MS);
    await deadlinesChanged(said + ": " + r.text);
  } catch (e) {
    b.disabled = false;
    b.focus();
    say($("deadlines-count"), "Nothing was changed: " + e.message);
  }
}

function deadlineRow(d, byKey) {
  const li = el("li");
  li.id = "dl-" + d.id;
  li.tabIndex = -1;
  const n = daysAway(d.due_on);
  const when = el("div", "when");
  when.append(el("strong", null, dayText(d.due_on)), el("span", "muted small", relDays(n)));
  const what = el("div", "what");
  const top = el("div");
  top.append(el("span", "kind small", DEADLINE_KIND[d.kind] || "Deadline"));
  if (n !== null && n <= 3) top.append(" ", pill("warn", n <= 0 ? "Closes today" : "Closes soon"));
  if (d.estimated) top.append(" ", pill("est", "Estimated"));
  what.append(top, el("div", null, d.what));
  const o = d.order_key ? byKey.get(d.order_key) : null;
  if (o) what.append(el("div", "muted small", [o.merchant, o.order_no ? "order " + o.order_no : null, o.ordered_on ? "ordered " + dayText(o.ordered_on) : null].filter(Boolean).join(" · ")));
  if (d.estimated) what.append(el("div", "muted small", "Estimated from the order date or the store's holiday return dates."));
  const b = button("Mark done", "secondary", "done-" + d.id, async () => {
    b.disabled = true;
    try {
      await api("/api/deadline/done", { id: d.id }, ACTION_TIMEOUT_MS);
      await deadlinesChanged("Marked done: " + d.what);
    } catch (e) {
      b.disabled = false;
      b.focus();
      say($("deadlines-count"), "Could not mark it done: " + e.message);
    }
  });
  li.append(when, what, b);
  return li;
}

// ------------------------------------------------------------------ alerts

async function loadAlerts() {
  const key = S.alertsAll ? "alerts-all" : "alerts-unseen";
  const a = await read(key, S.alertsAll ? "/api/alerts?all=1" : "/api/alerts");
  const body = $("alerts-list");
  const data = readState("alerts", [a], "the alerts", body);
  if (!data) {
    clear(body);
    say($("alerts-count"), "");
    S.sig.alerts = null;
    return;
  }
  if (!changed("alerts", [a])) return;
  const list = data[0].alerts;
  keepState(body, () => {
    clear(body);
    for (const x of list) body.append(alertRow(x));
    if (!list.length) body.append(el("li", "empty", S.alertsAll ? "No alerts." : "No unseen alerts."));
  });
  const unseen = list.filter((x) => !x.seen).length;
  say($("alerts-count"), S.alertsAll ? plural(list.length, "alert", "alerts") + ", " + unseen + " unseen." : plural(unseen, "unseen alert", "unseen alerts") + ".");
}

function alertRow(a) {
  const li = el("li", a.seen ? "seen" : "");
  li.id = "alert-" + a.id;
  const [style, glyph, label] = ALERT_KIND[a.kind] || ["", "•", "Alert"];
  const when = el("div", "when");
  when.append(el("strong", null, relTime(a.at)), el("span", "muted small", fullTime(a.at)));
  const what = el("div", "what");
  const kind = el("span", "akind " + style);
  const g = el("span", "glyph", glyph);
  g.setAttribute("aria-hidden", "true");
  kind.append(g, label);
  what.append(kind, el("div", null, a.title));
  if (a.body) what.append(el("div", "muted small", a.body));
  if (safeUrl(a.url)) what.append(extLink(a.url, "Open the page"));
  li.append(when, what);
  if (a.seen) li.append(el("span", "muted small", "Seen"));
  else li.append(button("Mark seen", "secondary", "seen-" + a.id, () => markSeen(a.id)));
  return li;
}

async function markSeen(id) {
  try {
    await api("/api/alert/seen", { id }, ACTION_TIMEOUT_MS);
  } catch (e) {
    showBanner("Could not mark the alert seen: " + e.message);
    return;
  }
  await loadTab(S.tab);
  if (S.tab !== "alerts") await read("alerts-unseen", "/api/alerts");
  updateCounts();
  // The row is gone; focus moves to the list's heading line instead of the page top.
  const next = $(S.tab === "alerts" ? "alerts-count" : "h-prices");
  if (next) {
    next.tabIndex = -1;
    next.focus();
  }
}

// ------------------------------------------------------------------ start

async function loadInfo() {
  try {
    const i = await api("/api/info");
    say($("version"), "v" + i.version);
  } catch (e) {
    say($("version"), "");
  }
}

async function loadKeys() {
  drawKeys(await read("keys", "/api/keys"));
}

function wire() {
  for (const t of TABS) $("tab-" + t).addEventListener("click", () => selectTab(t, false));
  document.querySelector(".tabs").addEventListener("keydown", (e) => {
    const i = TABS.indexOf(S.tab);
    let next = null;
    if (e.key === "ArrowRight") next = TABS[(i + 1) % TABS.length];
    else if (e.key === "ArrowLeft") next = TABS[(i - 1 + TABS.length) % TABS.length];
    else if (e.key === "Home") next = TABS[0];
    else if (e.key === "End") next = TABS[TABS.length - 1];
    if (next) {
      e.preventDefault();
      selectTab(next, true);
    }
  });
  // Buy Check, Gift Check and Resale Search open in this tab, with a link back here.
  for (const b of document.querySelectorAll("[data-tool]")) {
    b.addEventListener("click", async () => {
      b.disabled = true;
      try {
        const { url } = await api("/api/open", { tool: b.dataset.tool });
        location.href = url + "?back=" + location.port;
      } catch (e) {
        showBanner(e.message);
      } finally {
        b.disabled = false;
      }
    });
  }
  $("pref-theme").addEventListener("change", (e) => {
    S.theme = THEMES.includes(e.target.value) ? e.target.value : "system";
    applyPrefs();
    savePrefs();
    writeAddress();
  });
  $("pref-size").addEventListener("change", (e) => {
    S.size = SIZES.includes(e.target.value) ? e.target.value : "normal";
    applyPrefs();
    savePrefs();
    writeAddress();
  });
  $("track-form").addEventListener("submit", addTracking);
  $("watch-form").addEventListener("submit", addWatch);
  $("find-form").addEventListener("submit", findProducts);
  $("find-q").addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      clearFind();
    }
  });
  $("group-pick").addEventListener("change", (e) => {
    S.group = e.target.value;
    writeAddress();
    loadTab("compare");
  });
  const setAlerts = (all) => {
    S.alertsAll = all;
    $("alerts-unseen").setAttribute("aria-pressed", all ? "false" : "true");
    $("alerts-all").setAttribute("aria-pressed", all ? "true" : "false");
    writeAddress();
    loadTab("alerts");
  };
  $("alerts-unseen").addEventListener("click", () => setAlerts(false));
  $("alerts-all").addEventListener("click", () => setAlerts(true));
  $("alerts-unseen").setAttribute("aria-pressed", S.alertsAll ? "false" : "true");
  $("alerts-all").setAttribute("aria-pressed", S.alertsAll ? "true" : "false");
  window.addEventListener("beforeprint", () => {
    for (const d of document.querySelectorAll("details")) d.open = true;
  });
}

function start() {
  loadPrefs();
  readAddress();
  applyPrefs();
  wire();
  selectTab(S.tab, false);
  loadInfo();
  loadKeys();
  if (S.tab !== "home") {
    Promise.all([read("shipments", "/api/shipments"), read("watchlist", "/api/watchlist"), read("deadlines-7", "/api/deadlines?days=7"), read("mail", "/api/mail"), read("alerts-unseen", "/api/alerts")]).then(updateCounts);
  }
  setInterval(() => {
    if (document.visibilityState !== "visible") return;
    loadTab(S.tab);
    if (S.tab !== "home" && S.tab !== "alerts") read("alerts-unseen", "/api/alerts").then(updateCounts);
  }, POLL_MS);
  setInterval(() => {
    tickStamps();
    dropExpiredFinds(); // a throttled timer in a hidden tab still can't keep a result past its time
  }, 30000);
}

start();
