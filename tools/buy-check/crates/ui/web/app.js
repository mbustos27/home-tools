"use strict";
// buy-check window. Everything shown comes from this computer's buy-check server;
// text is always set with textContent, never parsed as HTML.

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

function el(tag, attrs = {}, ...kids) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === "class") n.className = v;
    else if (k === "text") n.textContent = v;
    else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
    else n.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat()) {
    if (kid == null || kid === false) continue;
    n.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
  }
  return n;
}

/** A link that only ever points at a web address, opened in a new tab without a referrer. */
function webLink(url, text) {
  const ok = typeof url === "string" && /^https?:\/\//i.test(url);
  return ok ? el("a", { href: url, target: "_blank", rel: "noopener noreferrer" }, text || url) : document.createTextNode(text || "");
}

async function api(path, body) {
  const opts = body === undefined
    ? { headers: { "X-Buy-Check": "1" } }
    : { method: "POST", headers: { "X-Buy-Check": "1", "Content-Type": "application/json" }, body: JSON.stringify(body) };
  const r = await fetch(path, opts);
  let data;
  try { data = await r.json(); } catch { throw new Error(`The buy-check server replied ${r.status}.`); }
  if (!r.ok) throw new Error(data.error || `Error ${r.status}`);
  return data;
}

const money = (v) => (v == null ? "?" : v === 0 ? "free" : `$${Number(v).toFixed(2)}`);
let STATE = null;

/* ---------- Tabs ---------- */
const TABS = ["check", "ebay", "gear", "history"];
function showTab(name, focus = false) {
  if (!TABS.includes(name)) name = "check";
  for (const t of TABS) {
    const tab = $(`#tab-${t}`), panel = $(`#panel-${t}`);
    const on = t === name;
    tab.setAttribute("aria-selected", on ? "true" : "false");
    tab.tabIndex = on ? 0 : -1;
    panel.hidden = !on;
  }
  if (focus) $(`#tab-${name}`).focus();
  history.replaceState(null, "", `#${name}`);
}
function setupTabs() {
  for (const t of TABS) $(`#tab-${t}`).addEventListener("click", () => showTab(t));
  $(".tabs").addEventListener("keydown", (e) => {
    const i = TABS.findIndex((t) => $(`#tab-${t}`).getAttribute("aria-selected") === "true");
    if (e.key === "ArrowRight") showTab(TABS[(i + 1) % TABS.length], true);
    else if (e.key === "ArrowLeft") showTab(TABS[(i + TABS.length - 1) % TABS.length], true);
  });
  showTab(location.hash.slice(1));
}

/* ---------- State ---------- */
async function loadState() {
  STATE = await api("/api/state");
  document.body.classList.toggle("business", STATE.edition === "business");
  $("#edition").textContent = STATE.edition;
  document.title = STATE.edition === "business" ? "Buy Check · business" : "Buy Check";
  $$(".business-only").forEach((n) => (n.hidden = STATE.edition !== "business"));
  fillSelect($("#f-category"), STATE.categories);
  fillSelect($("#f-connection"), STATE.ports);
  fillSelect($("#r-kind"), STATE.kinds.map((k) => [k.kind, k.label]));
  renderGear();
  renderHistory();
  renderEbayKeys();
  renderPairRequests();
  $("#load-page").hidden = !STATE.has_last_page;
  $("#autostart").checked = !!STATE.autostart;
}

function renderPaired() {
  const list = $("#paired");
  list.replaceChildren(...(STATE.paired_extensions.length ? STATE.paired_extensions.map((id) => el("li", {},
    el("code", {}, id), " ",
    el("button", { type: "button", class: "link", onclick: async () => {
      try {
        await api("/api/pair", { id, allow: false });
        await loadState();
      } catch (err) {
        alert(err.message);
      }
    } }, "Remove"))) : [el("li", { class: "hint" }, "None yet.")]));
}

function renderPairRequests() {
  renderPaired();
  const box = $("#pair-requests");
  box.replaceChildren(...STATE.pending_extensions.map((id) => {
    const answer = async (allow) => {
      try {
        await api("/api/pair", { id, allow });
        await loadState();
      } catch (err) {
        alert(err.message);
      }
    };
    return el("div", { class: "card notice" },
      el("h2", {}, "A browser extension wants to connect"),
      el("p", {}, "Allowing it lets it send product pages here for checking; it can't read or change anything else."),
      el("p", {}, "Check it's yours: the buy-check panel on the product page shows its id, and so does opera://extensions. Allow only if they match."),
      el("p", { class: "hint" }, "Asking: ", el("code", {}, id)),
      el("div", { class: "actions" },
        el("button", { type: "button", class: "primary", onclick: () => answer(true) }, "Allow"),
        el("button", { type: "button", class: "secondary", onclick: () => answer(false) }, "Ignore")));
  }));
}

function fillSelect(sel, options) {
  const keep = sel.value;
  while (sel.options.length > 1) sel.remove(1);
  for (const o of options) {
    const [value, label] = Array.isArray(o) ? o : [o, o];
    sel.add(new Option(label, value));
  }
  sel.value = keep;
}

/* ---------- Item form ---------- */
const form = () => $("#item-form");

function addRevision(r = {}) {
  const row = el("div", { class: "rev" },
    el("label", {}, "Model", el("input", { "data-rev": "model", value: r.model || "" })),
    el("label", {}, "Max drive (TB)", el("input", { "data-rev": "max_drive_tb", type: "number", min: "0", step: "1", value: r.max_drive_tb ?? "" })),
    el("label", {}, "Other difference", el("input", { "data-rev": "notes", value: r.notes || "", placeholder: "optional" })),
    el("button", { type: "button", class: "x", "aria-label": "Remove this revision", onclick: () => { row.remove(); scheduleCheck(); } }, "✕"),
  );
  $("#revisions").append(row);
}

// Facts the form has no field for (memory type, PCIe generation…), kept from what was
// read so the check still uses them. They belong to the category they were read with.
let extra = {};
// Whether the link was entered after the last fill, so an earlier item's link never
// gets attached to the next pasted listing.
let linkIsNew = false;

function readForm() {
  const item = extra.category === $("#f-category").value ? { ...extra.facts } : {};
  for (const n of $$("[name]", form())) {
    const t = n.dataset.type;
    let v;
    if (n.type === "checkbox") v = n.checked ? true : null;
    else if (t === "bool") v = n.value === "" ? null : n.value === "true";
    else if (t === "lines") v = n.value.split("\n").map((s) => s.trim()).filter(Boolean);
    else if (t === "int") v = n.value === "" ? null : parseInt(n.value, 10);
    else if (n.type === "number") v = n.value === "" ? null : parseFloat(n.value);
    else v = n.value;
    if (Array.isArray(v) ? v.length : v != null && v !== "") item[n.name] = v;
  }
  const revs = $$(".rev").map((row) => {
    const get = (k) => $(`[data-rev="${k}"]`, row).value.trim();
    const r = { model: get("model") };
    if (get("max_drive_tb")) r.max_drive_tb = parseFloat(get("max_drive_tb"));
    if (get("notes")) r.notes = get("notes");
    return r;
  }).filter((r) => r.model);
  if (revs.length) item.revisions = revs;
  return item;
}

function setForm(item) {
  form().reset();
  const shown = new Set([...$$("[name]", form()).map((n) => n.name), "revisions"]);
  extra = { category: item.category || "", facts: Object.fromEntries(Object.entries(item).filter(([k, v]) => !shown.has(k) && v != null)) };
  linkIsNew = false;
  $("#fetch-ebay").hidden = true;
  $("#read-notes").hidden = true;
  $("#revisions").replaceChildren();
  for (const n of $$("[name]", form())) {
    const v = item[n.name];
    if (v == null) continue;
    if (n.type === "checkbox") n.checked = !!v;
    else if (Array.isArray(v)) n.value = v.join("\n");
    else n.value = String(v);
  }
  for (const r of item.revisions || []) addRevision(typeof r === "string" ? { model: r } : r);
  $("#link-note").textContent = "";
  $("#link-note").className = "hint";
  scheduleCheck(0);
}

/* ---------- Pasted listing text ---------- */
function showPaste(open) {
  $("#paste-box").hidden = !open;
  $("#open-paste").hidden = open;
  $("#open-paste").setAttribute("aria-expanded", String(open));
  if (open) $("#paste-text").focus();
}

async function readPaste() {
  const box = $("#paste-text"), note = $("#link-note"), button = $("#read-paste");
  if (button.disabled) return;
  button.disabled = true;
  try {
    const r = await api("/api/paste", { text: box.value, url: linkIsNew ? $("#f-url").value : "" });
    setForm(r.item);
    note.textContent = "Filled from the text. Fix anything it got wrong; the check updates as you go.";
    $("#read-notes").replaceChildren(...r.read.map((n) => el("li", {}, n)));
    $("#read-notes").hidden = !r.read.length;
    box.value = "";
    showPaste(false);
    $("#open-paste").focus();
  } catch (err) {
    note.textContent = err.message;
    note.className = "hint bad";
  }
  button.disabled = false;
}

function setupPaste() {
  $("#open-paste").addEventListener("click", () => showPaste(true));
  const close = () => { $("#paste-text").value = ""; $("#link-note").textContent = ""; showPaste(false); $("#open-paste").focus(); };
  $("#close-paste").addEventListener("click", close);
  $("#read-paste").addEventListener("click", readPaste);
  $("#paste-text").addEventListener("keydown", (e) => {
    if (e.key === "Escape") close();
    else if (e.key === "Enter" && e.ctrlKey) readPaste();
  });
  // Typing in this box isn't an answer about the item.
  $("#paste-text").addEventListener("input", (e) => e.stopPropagation());
  $("#paste-text").addEventListener("change", (e) => e.stopPropagation());
}

/* ---------- Live check ---------- */
let checkTimer = null, checkSeq = 0;
function scheduleCheck(delay = 350) {
  clearTimeout(checkTimer);
  checkTimer = setTimeout(runCheck, delay);
}

async function runCheck(save = false) {
  const item = readForm();
  const box = $("#result");
  if (!item.title) {
    box.replaceChildren(el("p", { class: "empty" }, "Fill in what the listing says, starting with its title. The check updates as you type."));
    return null;
  }
  const seq = ++checkSeq;
  try {
    const res = await api("/api/check", { item, save });
    if (seq === checkSeq) renderResult(res);
    return res;
  } catch (e) {
    if (seq === checkSeq) box.replaceChildren(el("p", { class: "hint bad" }, e.message));
    return null;
  }
}

const GROUPS = [
  ["blocker", "Stops it working", "✕"],
  ["caution", "Worth knowing", "!"],
  ["question", "Check before buying", "?"],
  ["ok", "Checked and fine", "✓"],
];

function renderResult(r) {
  const kids = [];
  kids.push(el("div", { class: `verdict ${r.verdict.key}` },
    el("strong", {}, r.verdict.head), r.verdict.rest ? ` ${r.verdict.rest}` : ""));
  if (r.landed != null) {
    kids.push(el("p", { class: "total" }, "Landed total ", el("strong", {}, money(r.landed)),
      el("small", {}, r.partial ? " so far (shipping, bids or some accessory prices aren't known), before tax" : " before tax")));
  }
  if (r.link) {
    kids.push(el("p", { class: "hint" }, "Clean link: ", webLink(r.link.url), r.link.note ? ` (${r.link.note})` : ""));
  }
  if (r.needs.length) {
    kids.push(el("h2", {}, "Also buy"));
    for (const n of r.needs) {
      const price = n.approx_each != null ? ` · about ${money(n.approx_each * n.qty)}` : "";
      kids.push(el("div", { class: "need" },
        el("div", { class: "what" }, `${n.qty} × ${n.label}${price}`),
        el("p", {}, n.reason),
        webLink(n.search, "Search on Amazon (signed out)")));
    }
  }
  for (const [level, title, icon] of GROUPS) {
    const items = r.findings.filter((f) => f.level === level);
    if (!items.length) continue;
    kids.push(el("div", { class: `group ${level}` },
      el("h3", {}, title),
      el("ul", {}, items.map((f) => el("li", {}, el("span", { class: "dot", "aria-hidden": "true" }, icon), el("span", {}, f.text))))));
  }
  kids.push(el("p", { class: "hint" }, "You add to cart and pay yourself. buy-check never signs in."));
  $("#result").replaceChildren(...kids);
}

function setupCheck() {
  const f = form();
  f.addEventListener("input", (e) => { if (e.target.id !== "f-url") scheduleCheck(); });
  f.addEventListener("change", () => scheduleCheck());
  f.addEventListener("submit", (e) => e.preventDefault());
  $("#add-revision").addEventListener("click", () => addRevision());
  $("#clear-form").addEventListener("click", () => { setForm({}); $("#save-note").textContent = ""; });
  $("#save-report").addEventListener("click", async (e) => {
    const b = e.currentTarget;
    b.disabled = true;
    const res = await runCheck(true);
    b.disabled = false;
    $("#save-note").textContent = res?.saved ? `Saved ${res.saved}` : res ? "" : "Not saved.";
    if (res?.saved) loadState();
  });

  const url = $("#f-url");
  const onLink = async () => {
    const note = $("#link-note"), fetchBtn = $("#fetch-ebay");
    fetchBtn.hidden = true;
    note.className = "hint";
    linkIsNew = !!url.value.trim();
    if (!linkIsNew) { note.textContent = ""; scheduleCheck(0); return; }
    try {
      const r = await api("/api/link", { url: url.value });
      url.value = r.url;
      note.textContent = [r.asin ? `Amazon item ${r.asin}.` : "", r.note || "", r.ebay ? "eBay listing." : ""].filter(Boolean).join(" ");
      if (r.note) note.className = "hint warn";
      const seller = $("[name=seller]", f);
      if (r.seller && !seller.value) seller.value = r.seller;
      if (r.ebay) fetchBtn.hidden = !STATE?.ebay?.keys;
      if (r.ebay && !STATE?.ebay?.keys) note.textContent += " Add eBay keys (eBay tab) to fill this in automatically.";
    } catch (e) {
      note.textContent = e.message;
      note.className = "hint bad";
    }
    scheduleCheck(0);
  };
  url.addEventListener("change", onLink);
  url.addEventListener("paste", (e) => {
    const text = e.clipboardData?.getData("text") || "";
    if (/\S\s+\S/.test(text)) {
      // Several words aren't a link: read them as the listing.
      e.preventDefault();
      showPaste(true);
      $("#paste-text").value = text;
      readPaste();
    } else setTimeout(onLink, 0);
  });
  $("#load-page").addEventListener("click", async () => {
    try {
      const r = await api("/api/last-page");
      if (r.item) {
        setForm(r.item);
        $("#link-note").textContent = "Loaded what the extension read. Fix anything it got wrong; the check updates as you go.";
      }
    } catch (err) {
      alert(err.message);
    }
  });
  $("#fetch-ebay").addEventListener("click", async (e) => {
    const b = e.currentTarget;
    b.disabled = true;
    try {
      const r = await api("/api/ebay/item", { link: url.value });
      setForm(r.item);
      $("#link-note").textContent = "Filled from eBay. Add the category, connection and box contents from the listing.";
    } catch (err) {
      $("#link-note").textContent = err.message;
      $("#link-note").className = "hint bad";
    }
    b.disabled = false;
  });
}

/* ---------- eBay ---------- */
function renderEbayKeys() {
  const box = $("#ebay-keys");
  const k = STATE.ebay;
  if (k.keys) {
    box.hidden = true;
    return;
  }
  box.hidden = false;
  box.replaceChildren(
    el("h2", {}, "eBay keys needed"),
    el("p", {}, "Searching uses eBay's official API with your own developer keys (free at developer.ebay.com → Application Keys; use the Production set). buy-check never signs in to eBay."),
    el("p", {}, "Put them in ", el("code", {}, k.path || "ebay-keys.toml"), " as client_id = \"…\" and client_secret = \"…\", then reload this page."),
    k.error ? el("p", { class: "hint bad" }, k.error) : null,
  );
}

function setupEbay() {
  $("#ebay-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const f = e.currentTarget, note = $("#ebay-note"), list = $("#ebay-results");
    const d = Object.fromEntries(new FormData(f));
    const body = {
      query: d.query,
      condition: d.condition,
      max_price: d.max_price ? parseFloat(d.max_price) : null,
      zip: d.zip || null,
      radius: d.radius ? parseInt(d.radius, 10) : null,
      limit: 20,
    };
    note.className = "hint";
    note.textContent = "Searching…";
    list.replaceChildren();
    try {
      const r = await api("/api/ebay/search", body);
      note.textContent = r.hits.length ? `${r.hits.length} listings` : "No listings found.";
      list.replaceChildren(...r.hits.map(hitCard));
    } catch (err) {
      note.textContent = err.message;
      note.className = "hint bad";
    }
  });
}

function hitCard(h) {
  const meta = [h.condition, h.auction ? "auction" : null, `seller ${h.seller}${h.feedback ? ` (${h.feedback})` : ""}`, h.location]
    .filter(Boolean).join(" · ");
  const check = el("button", { type: "button", class: "primary" }, "Check this");
  check.addEventListener("click", async () => {
    check.disabled = true;
    try {
      const r = await api("/api/ebay/item", { link: h.url || h.item_number });
      setForm(r.item);
      showTab("check");
      $("#link-note").textContent = "Filled from eBay. Add the category, connection and box contents from the listing.";
    } catch (err) {
      alert(err.message);
    }
    check.disabled = false;
  });
  return el("li", { class: "card hit" },
    el("div", {},
      el("div", { class: "title" }, h.title),
      el("div", { class: "meta" }, meta),
      h.has_variations ? el("div", { class: "hint warn" }, "Has variations: open it on eBay, pick one, and paste that link into Check.") : null),
    el("div", { class: "btns" },
      el("span", { class: "price" }, `${money(h.price)} `, el("small", { class: "meta" }, `+ ${money(h.shipping)} ship`)),
      h.has_variations ? null : check,
      h.url ? webLink(h.url, "Open on eBay") : null));
}

/* ---------- Gear ---------- */
function renderGear() {
  const err = $("#setup-error");
  err.hidden = !STATE.setup_error;
  err.textContent = STATE.setup_error || "";
  $("#setup-path").textContent = `${STATE.data_dir}\\setup.toml`;
  const gear = STATE.setup?.gear || [];
  const pc = gear.find((g) => g.kind.toLowerCase() === "computer");
  $("#computer").replaceChildren(
    pc ? el("p", {}, pc.name) : el("p", { class: "hint" }, "No computer in setup.toml yet."),
    pc && pc.ports.length ? el("div", { class: "chips" }, pc.ports.map((p) => el("span", { class: "chip" }, p))) : el("p", { class: "hint warn" }, "Ports not listed: detect them below."),
  );
  const hw = STATE.hardware;
  $("#inside").replaceChildren(...(hw ? [
    el("p", {}, `${hw.board} · ${hw.cpu}`),
    hw.ram.length ? el("p", {}, `Memory: ${hw.ram.map((r) => `${r.capacity_gb} GB`).join(" + ")} = ${hw.ram.reduce((n, r) => n + r.capacity_gb, 0)} GB ${(hw.ram[0].memory_type || "").toUpperCase()}`
      + `${hw.ram[0].speed_mts ? `, running at ${hw.ram[0].speed_mts} MT/s` : ""}`) : null,
    hw.below_rated ? el("p", { class: "hint warn" }, `Your memory is rated ${hw.below_rated[1]} MT/s but runs at ${hw.below_rated[0]}. Turn on EXPO in the BIOS to get the full speed.`) : null,
    hw.nvme.length ? el("p", {}, `M.2 drives: ${hw.nvme.join(", ")}`) : null,
    hw.sata.length ? el("p", {}, `SATA drives: ${hw.sata.join(", ")}`) : null,
    hw.gpus.length ? el("p", {}, `Graphics: ${hw.gpus.join(", ")}`) : null,
    el("p", {}, `Bluetooth: ${hw.bluetooth ? "yes" : "none found"}`),
    el("p", { class: "hint" }, `Read ${hw.read_on}. Detect again after changing parts.`),
  ] : [el("p", { class: STATE.hardware_error ? "hint bad" : "hint" }, STATE.hardware_error
      ? `hardware.toml couldn't be read (${STATE.hardware_error}).`
      : "Not read yet: use Detect from this PC (Computer card) and save, so memory, M.2 and graphics card checks know what's installed.")]));
  const drives = gear.filter((g) => g.kind.toLowerCase() === "drive");
  $("#drives tbody").replaceChildren(...drives.map((d) => el("tr", {},
    el("td", {}, d.name),
    el("td", {}, d.capacity_gb ? (d.capacity_gb >= 1000 ? `${d.capacity_gb / 1000} TB` : `${d.capacity_gb} GB`) : "?"),
    el("td", {}, d.form_factor ? `${d.form_factor}${d.form_factor === "m.2" ? "" : "\""}` : "?"),
    el("td", {}, (d.interface || "?").toUpperCase()),
    el("td", {}, d.internal ? "inside the PC" : "external"))));
  $("#owned").replaceChildren(...(STATE.owned.length
    ? STATE.owned.map((o) => el("li", {}, `${o.qty} × ${o.label}`))
    : [el("li", { class: "hint" }, "None recorded.")]));
  const other = gear.filter((g) => !["drive", "computer"].includes(g.kind.toLowerCase()) && !STATE.kinds.some((k) => k.kind === g.kind));
  $("#other-gear").replaceChildren(...(other.length
    ? other.map((g) => el("li", {}, `${g.name} `, el("span", { class: "hint" }, `(${g.kind}${g.model ? `, ${g.model}` : ""})`)))
    : [el("li", { class: "hint" }, "Nothing else listed.")]));
}

function setupGear() {
  $("#detect").addEventListener("click", async (e) => {
    const out = $("#detect-result"), apply = $("#detect-apply");
    e.currentTarget.disabled = true;
    apply.hidden = true;
    out.replaceChildren("Reading this PC's motherboard…");
    try {
      const d = await api("/api/detect", {});
      if (!d.board) {
        out.replaceChildren(`Motherboard: ${d.maker} ${d.product}. It isn't in the boards table yet: its spec page has the ports, and they can be added to boards.toml.`);
      } else {
        out.replaceChildren(
          el("p", {}, `Motherboard: ${d.maker} ${d.product}`),
          el("ul", { class: "plain" }, d.inside.split("\n").filter(Boolean).map((line) => el("li", {}, line))),
          el("div", { class: "chips" }, d.board.ports.map((p) => el("span", { class: "chip" }, p))),
          d.board.front.length ? el("p", {}, `Front header (only if your case has the port): ${d.board.front.join(", ")}`) : null,
          d.board.note ? el("p", {}, d.board.note) : null,
          el("p", {}, "From ", webLink(d.board.source, "the maker's spec page"), `, checked ${d.board.checked}.`));
        const current = (STATE.setup?.gear || []).find((g) => g.kind.toLowerCase() === "computer")?.ports || [];
        const extra = current.filter((p) => !d.board.ports.some((b) => b.toLowerCase() === p.toLowerCase()));
        if (extra.length) out.append(el("p", {}, `Saving keeps the ports you added yourself: ${extra.join(", ")}.`));
        apply.hidden = false;
      }
    } catch (err) {
      out.replaceChildren(el("span", { class: "bad" }, err.message));
    }
    e.currentTarget.disabled = false;
  });
  $("#detect-apply").addEventListener("click", async (e) => {
    e.currentTarget.disabled = true;
    try {
      const r = await api("/api/detect/apply", {});
      const kept = r.kept.length ? ` Kept the ports you added yourself: ${r.kept.join(", ")}.` : "";
      const parts = r.parts_error ? ` The parts inside couldn't be read: ${r.parts_error}` : "";
      $("#detect-result").replaceChildren(`Saved. The old setup was kept as ${r.backup}.${kept}${parts}`);
      e.currentTarget.hidden = true;
      await loadState();
      scheduleCheck(0);
    } catch (err) {
      $("#detect-result").replaceChildren(el("span", { class: "bad" }, err.message));
    }
    e.currentTarget.disabled = false;
  });
  $("#open-folder").addEventListener("click", () => api("/api/open-folder", {}).catch((err) => alert(err.message)));
  $("#autostart").addEventListener("change", async (e) => {
    const box = e.currentTarget, note = $("#autostart-note");
    box.disabled = true;
    note.className = "hint";
    note.textContent = box.checked ? "Setting it up…" : "Turning it off…";
    try {
      const r = await api("/api/autostart", { on: box.checked });
      note.textContent = r.message;
    } catch (err) {
      box.checked = !box.checked;
      note.className = "hint bad";
      note.textContent = err.message;
    }
    box.disabled = false;
  });
  $("#quit").addEventListener("click", async () => {
    if (!confirm("Stop buy-check? The browser extension can't check pages until it runs again.")) return;
    await api("/api/quit", {}).catch(() => {});
    document.body.replaceChildren(el("main", {}, el("div", { class: "card" },
      el("h2", {}, "buy-check stopped"),
      el("p", {}, STATE.autostart ? "It starts again when you sign in to Windows." : `Start it again with ${STATE.program} ui.`))));
  });
}

/* ---------- History ---------- */
function renderHistory() {
  const rows = [...STATE.ledger].reverse();
  $("#ledger tbody").replaceChildren(...(rows.length ? rows.map((e) => el("tr", {},
    el("td", {}, e.date), el("td", {}, e.event), el("td", {}, e.title, e.note ? el("div", { class: "hint" }, e.note) : null),
    el("td", {}, String(e.qty)), el("td", {}, e.price != null ? money(e.price) : ""))) : [el("tr", {}, el("td", { colspan: "5", class: "hint" }, "Nothing recorded yet."))]));
  $("#reports").replaceChildren(...(STATE.reports.length ? STATE.reports.map((name) => el("li", {},
    el("button", { type: "button", class: "link", onclick: () => openReport(name) }, name.replace(/\.md$/, "")))) : [el("li", { class: "hint" }, "No saved reports yet.")]));
}

async function openReport(name) {
  const view = $("#report-view");
  try {
    const r = await api(`/api/report?name=${encodeURIComponent(name)}`);
    view.replaceChildren(...renderMarkdown(r.markdown));
    view.hidden = false;
    view.scrollIntoView({ behavior: "smooth", block: "start" });
  } catch (err) {
    alert(err.message);
  }
}

/** The small Markdown the reports use: headings, bullet lists, bold, bare links. */
function renderMarkdown(md) {
  const out = [];
  let list = null;
  const inline = (text) => {
    const parts = [];
    for (const piece of text.split(/(\*\*[^*]+\*\*|https?:\/\/\S+)/g)) {
      if (!piece) continue;
      if (piece.startsWith("**") && piece.endsWith("**")) parts.push(el("strong", {}, piece.slice(2, -2)));
      else if (/^https?:\/\//.test(piece)) parts.push(webLink(piece));
      else parts.push(piece);
    }
    return parts;
  };
  for (const line of md.split("\n")) {
    if (line.startsWith("# ")) { list = null; out.push(el("h1", {}, line.slice(2))); }
    else if (line.startsWith("## ")) { list = null; out.push(el("h2", {}, line.slice(3))); }
    else if (line.startsWith("- ")) {
      if (!list) { list = el("ul"); out.push(list); }
      list.append(el("li", {}, inline(line.slice(2))));
    } else if (line.startsWith("  ") && list && list.lastChild) {
      list.lastChild.append(el("br"), ...inline(line.trim()));
    } else if (line.trim()) { list = null; out.push(el("p", {}, inline(line))); }
    else list = null;
  }
  return out;
}

function setupHistory() {
  $("#record-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const d = Object.fromEntries(new FormData(e.currentTarget));
    const note = $("#record-note");
    try {
      await api("/api/record", {
        event: d.event, title: d.title, kind: d.kind || null,
        qty: d.qty ? parseInt(d.qty, 10) : 1, price: d.price ? parseFloat(d.price) : null,
        model: d.model || null, asin: d.asin || null, note: d.note || null,
      });
      note.className = "hint";
      note.textContent = `Recorded: ${d.event} ${d.qty || 1} × ${d.title}.`;
      e.currentTarget.reset();
      await loadState();
      scheduleCheck(0);
    } catch (err) {
      note.className = "hint bad";
      note.textContent = err.message;
    }
  });
}

/* ---------- Start ---------- */
document.addEventListener("DOMContentLoaded", async () => {
  setupTabs();
  setupCheck();
  setupPaste();
  setupEbay();
  setupGear();
  setupHistory();
  try {
    await loadState();
  } catch (e) {
    $("#result").replaceChildren(el("p", { class: "hint bad" }, `Couldn't load: ${e.message}`));
  }
  // Coming back to this tab (e.g. after the extension asked to connect) refreshes it.
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") loadState().catch(() => {});
  });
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
