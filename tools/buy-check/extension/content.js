"use strict";
// buy-check content script. Runs only on product pages (see manifest.json).
//
// What it reads: the product's title, price, spec table, bullet points, box
// contents, variations, seller, condition, and the delivery date and shipping price.
// What it never reads or touches: your name, address, cart, orders, account, or
// anything you type. From text blocks that can also hold your name and address
// (Amazon's delivery box), only short pattern matches are kept: a date, a price.
// It never clicks anything on the page.

(() => {
  if (window.__buyCheck) return;
  window.__buyCheck = true;

  const MAX_TEXT = 600;
  const MAX_ROWS = 150;
  const host = location.hostname;
  const site = host.includes("amazon.") ? "amazon" : host.includes("ebay.") ? "ebay" : "other";

  // Left-to-right / right-to-left marks and non-breaking spaces Amazon puts in spec values.
  const INVISIBLE = new RegExp("[" + String.fromCharCode(0x200e, 0x200f, 0xa0) + "]", "g");
  // Text without any <script>/<style> inside (Amazon puts scripts in some spec cells).
  const text = (node) => {
    if (!node) return "";
    let t = node.textContent;
    if (node.querySelector && node.querySelector("script, style")) {
      const copy = node.cloneNode(true);
      copy.querySelectorAll("script, style").forEach((n) => n.remove());
      t = copy.textContent;
    }
    return t.replace(INVISIBLE, " ").replace(/\s+/g, " ").trim();
  };
  const cut = (s) => (s && s.length > MAX_TEXT ? s.slice(0, MAX_TEXT) : s) || null;
  const first = (...sels) => {
    for (const s of sels) {
      const t = text(document.querySelector(s));
      if (t) return t;
    }
    return "";
  };
  const all = (sel) => [...document.querySelectorAll(sel)];
  const match = (s, re) => {
    const m = s && s.match(re);
    return m ? m[0].trim() : null;
  };

  // Only exact month words followed by a day, so a place name ("Decatur 30030") never reads as a date.
  const MONTH = "(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|June?|July?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)";
  const DATE_RE = new RegExp(`\\b${MONTH}\\.?\\s+\\d{1,2}\\b(?:\\s*-\\s*(?:${MONTH}\\.?\\s+)?\\d{1,2}\\b)?`, "g");
  const SHIP_RE = /FREE\s+(?:delivery|shipping)|\$\s?[\d,]+(?:\.\d\d)?\s+(?:delivery|shipping)|Free\s+shipping/i;
  const MINIMUM_RE = /over \$|orders over|on \$[\d,.]+ of|of eligible items/i;
  // Keywords only: no free-running text, which could run on into "Deliver to <name>".
  const RETURNS_RE = new RegExp(`FREE Returns|Non-returnable|No returns|Returnable until ${MONTH}\\.? \\d{1,2}|\\b\\d{1,3}[- ]days? returns?\\b`, "i");
  /** Every date in a block, joined; the server takes the latest. */
  const dates = (s) => (s && s.match(DATE_RE) ? s.match(DATE_RE).join(" - ") : null);
  /** "FREE delivery" only when there's no minimum order attached. */
  const shippingFrom = (s) => (s && MINIMUM_RE.test(s) ? null : match(s, SHIP_RE));

  function rowsFrom(selector) {
    const rows = [];
    for (const tr of all(`${selector} tr`)) {
      const cells = tr.querySelectorAll("th, td");
      if (cells.length === 2) rows.push([text(cells[0]), text(cells[1])]);
    }
    return rows;
  }

  function jsonLdProduct() {
    for (const s of all('script[type="application/ld+json"]')) {
      let data;
      try { data = JSON.parse(s.textContent); } catch { continue; }
      const items = Array.isArray(data) ? data : data["@graph"] ? data["@graph"] : [data];
      for (const it of items) {
        const t = it && it["@type"];
        if (t === "Product" || (Array.isArray(t) && t.includes("Product"))) {
          // Keep only product fields; drop reviews and anything else.
          const { name, mpn, model, sku, brand, offers } = it;
          const o = Array.isArray(offers) ? offers[0] : offers;
          return {
            "@type": "Product", name, mpn, model, sku,
            brand: brand && (brand.name || brand),
            offers: o ? { price: o.price, priceCurrency: o.priceCurrency, itemCondition: o.itemCondition, seller: o.seller && { name: o.seller.name } } : undefined,
          };
        }
      }
    }
    return null;
  }

  function amazon() {
    const specs = [
      ...rowsFrom("#productDetails_techSpec_section_1"),
      ...rowsFrom("#productDetails_techSpec_section_2"),
      ...rowsFrom("#productDetails_detailBullets_sections1"),
      ...rowsFrom("#productOverview_feature_div"),
      ...rowsFrom("#tech"),
      ...rowsFrom(".prodDetTable"),
    ];
    for (const li of all("#detailBullets_feature_div li")) {
      const t = text(li);
      const i = t.indexOf(":");
      if (i > 0) specs.push([t.slice(0, i).trim(), t.slice(i + 1).trim()]);
    }
    const delivery = text(document.querySelector("#mir-layout-DELIVERY_BLOCK"));
    const buybox = text(document.querySelector("#desktop_buybox")) || text(document.querySelector("#buybox"));

    // Variation picker (classic twister, then the newer inline twister).
    let variationKind = null, variations = [], selected = null;
    const dim = document.querySelector('#twister [id^="variation_"]');
    if (dim) {
      variationKind = text(dim.querySelector(".a-form-label")).replace(/:$/, "") || null;
      variations = [...dim.querySelectorAll("li[title]")].map((li) => li.getAttribute("title").replace(/^Click to select\s*/i, "").trim());
      selected = text(dim.querySelector(".selection")) || null;
    } else {
      const row = document.querySelector('[id^="inline-twister-row-"]');
      if (row) {
        variationKind = text(row.querySelector('[id^="inline-twister-dim-title-"]')).replace(/:.*$/, "") || null;
        variations = [...row.querySelectorAll("li .swatch-title-text-display, li .swatch-title-text, li .a-button-text")].map(text).filter(Boolean);
        selected = text(row.querySelector('[id^="inline-twister-expanded-dimension-text-"]')) || null;
      }
    }
    return {
      title: first("#productTitle"),
      // `.priceToPay` is the price you'd pay; the first `.a-price` can be the crossed-out list price.
      price: first(
        "#corePriceDisplay_desktop_feature_div .priceToPay .a-offscreen",
        "#corePrice_feature_div .a-price .a-offscreen",
        "#apex_desktop .priceToPay .a-offscreen",
        "#price_inside_buybox",
      ) || (() => {
        const w = first("#corePriceDisplay_desktop_feature_div .priceToPay .a-price-whole").replace(/\D/g, "");
        const f = first("#corePriceDisplay_desktop_feature_div .priceToPay .a-price-fraction").replace(/\D/g, "");
        return w ? `$${w}.${f || "00"}` : "";
      })(),
      shipping: shippingFrom(delivery),
      delivery: dates(delivery),
      condition: document.querySelector("#usedOnlyBuybox, #usedOnlyBuybox_feature_div")
        ? first("#usedOnlyBuybox .a-text-bold", "#usedOnlyBuybox_feature_div .a-text-bold") || "Used"
        : null,
      seller: first("#merchantInfoFeature_feature_div .offer-display-feature-text-message", '#tabular-buybox [tabular-attribute-name="Sold by"] .tabular-buybox-text'),
      ships_from: first("#fulfillerInfoFeature_feature_div .offer-display-feature-text-message", '#tabular-buybox [tabular-attribute-name="Ships from"] .tabular-buybox-text'),
      returns: match(buybox, RETURNS_RE),
      specs,
      bullets: all("#feature-bullets li").map(text).filter(Boolean),
      in_box: all("#witb-content-list li, #whatsInTheBoxDeck li").map(text).filter(Boolean),
      variation_kind: variationKind,
      variations: [...new Set(variations.filter(Boolean))],
      selected_variation: selected,
    };
  }

  function ebay() {
    const specs = [];
    for (const lv of all(".ux-layout-section-evo .ux-labels-values, .ux-layout-section--features .ux-labels-values")) {
      const k = text(lv.querySelector(".ux-labels-values__labels"));
      const v = text(lv.querySelector(".ux-labels-values__values"));
      if (k && v) specs.push([k.replace(/:$/, ""), v]);
    }
    const shipping = text(document.querySelector(".ux-labels-values--shipping .ux-labels-values__values"));
    const delivery = text(document.querySelector(".ux-labels-values--deliverto .ux-labels-values__values"));
    return {
      title: first("h1.x-item-title__mainTitle", "h1"),
      price: first(".x-price-primary .ux-textspans", ".x-bin-price__content .x-price-primary", ".x-bid-price .ux-textspans"),
      shipping: /free/i.test(shipping) ? "Free shipping" : match(shipping, /\$\s?[\d,]+(?:\.\d\d)?/) && `${match(shipping, /\$\s?[\d,]+(?:\.\d\d)?/)} shipping`,
      delivery: dates(delivery),
      seller: first(".x-sellercard-atf__info__about-seller a span", ".x-sellercard-atf__info__about-seller"),
      condition: first(".x-item-condition-text .ux-textspans", '[data-testid="x-item-condition"] .ux-textspans'),
      returns: match(text(document.querySelector(".ux-labels-values--returns .ux-labels-values__values")), /No returns|\d+\s+days? returns?[^.]{0,30}|returns accepted/i),
      auction: !!document.querySelector(".x-bid-price, #bidBtn_btn, [data-testid='x-bid-action']"),
      specs,
    };
  }

  // Other stores: the schema.org product block, the page heading, and rows from
  // spec sections only (an element whose id or class says "spec"). Rows whose label
  // sounds personal are dropped, just in case.
  const PERSONAL_RE = /deliver|ship to|pickup|pick up|store|account|zip|postal|address|name|e-?mail|phone|order|member|reward|card/i;
  function generic() {
    const specs = [];
    for (const box of all('[id*="spec" i], [class*="spec" i]')) {
      for (const tr of box.querySelectorAll("tr")) {
        const cells = tr.querySelectorAll("th, td");
        if (cells.length === 2) specs.push([text(cells[0]), text(cells[1])]);
      }
      for (const dt of box.querySelectorAll("dt")) {
        const dd = dt.nextElementSibling;
        if (dd && dd.tagName === "DD") specs.push([text(dt), text(dd)]);
      }
      if (specs.length >= MAX_ROWS) break;
    }
    return { title: first("main h1", "h1"), specs: specs.filter(([k]) => !PERSONAL_RE.test(k)) };
  }

  function readPage() {
    const base = site === "amazon" ? amazon() : site === "ebay" ? ebay() : generic();
    const page = {
      site,
      url: location.href.split("#")[0],
      title: cut(base.title),
      price: cut(base.price),
      shipping: cut(base.shipping),
      delivery: cut(base.delivery),
      seller: cut(base.seller),
      ships_from: cut(base.ships_from),
      condition: cut(base.condition),
      returns: cut(base.returns),
      auction: !!base.auction,
      specs: (base.specs || []).filter(([k, v]) => k && v).slice(0, MAX_ROWS).map(([k, v]) => [cut(k), cut(v)]),
      bullets: (base.bullets || []).slice(0, MAX_ROWS).map(cut),
      in_box: (base.in_box || []).slice(0, MAX_ROWS).map(cut),
      variation_kind: cut(base.variation_kind),
      variations: (base.variations || []).slice(0, MAX_ROWS).map(cut),
      selected_variation: cut(base.selected_variation),
      json_ld: jsonLdProduct(),
    };
    for (const k of Object.keys(page)) if (page[k] === null || page[k] === "") delete page[k];
    return page;
  }

  /* ---------------- Panel ---------------- */
  const hostEl = document.createElement("div");
  hostEl.id = "buy-check-panel";
  const root = hostEl.attachShadow({ mode: "closed" });
  root.innerHTML = `<style>
    :host { all: initial; }
    .wrap { position: fixed; right: 16px; bottom: 16px; z-index: 2147483647; font: 14px/1.45 "Segoe UI", system-ui, sans-serif; color: #12211f; }
    .pill { display: flex; align-items: center; gap: 8px; border: 0; border-radius: 999px; padding: 8px 14px; cursor: pointer;
            background: #0f766e; color: #fff; font: inherit; font-weight: 600; box-shadow: 0 4px 16px rgb(0 0 0 / 25%); }
    .pill .dot { width: 10px; height: 10px; border-radius: 50%; background: #fff; }
    .pill.ready .dot { background: #4ade80; } .pill.almost .dot { background: #fbbf24; }
    .pill.blocked .dot { background: #f87171; } .pill.buy .dot { background: #93c5fd; } .pill.off .dot, .pill.none .dot { background: #9ca3af; }
    .pill.none { background: #55615f; opacity: .85; }
    .card { width: min(380px, calc(100vw - 32px)); max-height: min(70vh, 640px); overflow: auto; background: #fff; border-radius: 14px;
            box-shadow: 0 8px 32px rgb(0 0 0 / 28%); padding: 14px 16px; margin-bottom: 10px; border: 1px solid #d9e2e1; }
    .top { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 8px; }
    .brand { font-weight: 700; color: #0f766e; }
    select, button.small { font: inherit; font-size: 12px; border: 1px solid #d9e2e1; border-radius: 8px; padding: 3px 8px; background: #fff; color: #12211f; cursor: pointer; }
    .verdict { border-radius: 10px; padding: 8px 10px; margin: 6px 0 10px; }
    .verdict.ready { background: #dcfce7; color: #166534; } .verdict.almost { background: #fef3c7; color: #8a5a00; }
    .verdict.blocked { background: #fee4e2; color: #b42318; } .verdict.buy { background: #dbeafe; color: #1d4ed8; }
    .verdict.none { background: #eef2f1; color: #55615f; }
    h3 { font-size: 11px; text-transform: uppercase; letter-spacing: .06em; color: #55615f; margin: 12px 0 4px; }
    ul { margin: 0; padding-left: 18px; } li { margin: 3px 0; }
    .need { border-left: 3px solid #0f766e; padding: 4px 0 4px 10px; margin: 6px 0; }
    .need b { display: block; }
    .muted { color: #55615f; font-size: 12px; }
    a { color: #0f766e; }
    details summary { cursor: pointer; color: #55615f; font-size: 12px; margin-top: 10px; }
    .actions { display: flex; gap: 8px; margin-top: 12px; flex-wrap: wrap; }
    @media (prefers-color-scheme: dark) {
      .card { background: #162120; color: #e6efee; border-color: #2a3a38; }
      select, button.small { background: #0f1918; color: #e6efee; border-color: #2a3a38; }
      .muted, h3, details summary { color: #9fb0ad; } a, .brand { color: #2dd4bf; } .need { border-color: #2dd4bf; }
      .verdict.ready { background: #12301f; color: #86efac; } .verdict.almost { background: #33270b; color: #fcd34d; }
      .verdict.blocked { background: #3b1512; color: #fda29b; } .verdict.buy { background: #142846; color: #93c5fd; }
    }
  </style><div class="wrap"></div>`;
  const wrap = root.querySelector(".wrap");
  document.documentElement.append(hostEl);

  const el = (tag, attrs = {}, ...kids) => {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (v == null) continue;
      if (k === "class") n.className = v;
      else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
      else n.setAttribute(k, v);
    }
    for (const kid of kids.flat()) if (kid != null && kid !== false) n.append(kid instanceof Node ? kid : document.createTextNode(String(kid)));
    return n;
  };
  const link = (url, label) => (/^https?:\/\//i.test(url || "") ? el("a", { href: url, target: "_blank", rel: "noopener noreferrer" }, label) : label);
  const money = (v) => (v == null ? "?" : v === 0 ? "free" : `$${Number(v).toFixed(2)}`);

  let open = false, last = null, compare = null, editionNow = "personal";
  chrome.storage.local.get(["open", "edition"]).then((s) => {
    open = !!s.open;
    editionNow = s.edition === "business" ? "business" : "personal";
    render();
  });

  function pill(cls, label) {
    return el("button", { class: `pill ${cls}`, "aria-expanded": String(open), onclick: () => { open = !open; chrome.storage.local.set({ open }); render(); } },
      el("span", { class: "dot" }), label);
  }

  function editionPicker() {
    const sel = el("select", { "aria-label": "Edition", onchange: async (e) => {
      await chrome.runtime.sendMessage({ type: "set-edition", edition: e.target.value });
      editionNow = e.target.value;
      run();
    } }, el("option", { value: "personal" }, "Personal"), el("option", { value: "business" }, "Business"));
    sel.value = editionNow;
    return sel;
  }

  function render() {
    const r = last;
    let cls = "off", label = "buy-check: checking…", body = [];
    if (!r) {
      body = [el("p", { class: "muted" }, "Reading this page…")];
    } else if (r.offline) {
      label = "buy-check isn't running";
      body = [el("p", {}, "Start the buy-check window on your PC, then reload this page:"), el("p", { class: "muted" }, `buy-${r.edition} ui`)];
    } else if (r.pair) {
      label = "buy-check: allow this extension";
      body = [
        el("p", {}, "The buy-check window needs to allow this extension once."),
        el("p", { class: "muted" }, `This extension's id: ${chrome.runtime.id}. The window shows the id asking to connect; they should match.`),
        el("div", { class: "actions" }, el("button", { class: "small", onclick: () => chrome.runtime.sendMessage({ type: "open-window" }) }, "Open the window"),
          el("button", { class: "small", onclick: run }, "I allowed it")),
      ];
    } else if (r.error) {
      label = "buy-check: couldn't check";
      body = [el("p", {}, r.error)];
    } else {
      const d = r.data;
      cls = d.verdict.key;
      label = d.verdict.key === "none" ? "buy-check" : `buy-check: ${d.verdict.head}`;
      body.push(el("div", { class: `verdict ${d.verdict.key}` }, el("b", {}, d.verdict.head), d.verdict.rest ? ` ${d.verdict.rest}` : ""));
      if (d.landed != null) body.push(el("p", {}, "Landed total ", el("b", {}, money(d.landed)), el("span", { class: "muted" }, d.partial ? " so far, before tax" : " before tax")));
      if (d.needs.length) {
        body.push(el("h3", {}, "Also buy"));
        for (const n of d.needs) {
          const price = n.approx_each != null ? ` · about ${money(n.approx_each * n.qty)}` : "";
          body.push(el("div", { class: "need" }, el("b", {}, `${n.qty} × ${n.label}${price}`), el("span", { class: "muted" }, n.reason), el("br"), link(n.search, "Search on Amazon")));
        }
      }
      for (const [level, title] of [["blocker", "Stops it working"], ["caution", "Worth knowing"], ["question", "Check before buying"]]) {
        const items = d.findings.filter((f) => f.level === level);
        if (items.length) body.push(el("h3", {}, title), el("ul", {}, items.map((f) => el("li", {}, f.text))));
      }
      if (compare) {
        const c = compare.data;
        body.push(el("h3", {}, "Elsewhere"));
        if (compare.pending) body.push(el("p", { class: "muted" }, "Checking eBay for the same model…"));
        else if (!compare.ok) body.push(el("p", { class: "muted" }, compare.error || "Couldn't compare prices."));
        else if (!c.available) body.push(el("p", { class: "muted" }, c.reason));
        else if (!c.found) body.push(el("p", { class: "muted" }, `No new eBay listings for ${c.query}.`));
        else {
          const b = c.best;
          const ship = b.shipping_known ? "" : " + shipping";
          const verdict = c.saving == null ? "" : c.saving > 0.5 ? ` · $${c.saving.toFixed(2)} cheaper` : c.saving < -0.5 ? " · not cheaper" : " · about the same";
          body.push(el("p", {}, "eBay, new: ", el("b", {}, `${money(b.total)}${ship}`), verdict),
            el("p", { class: "muted" }, `${b.seller}${b.feedback ? ` (${b.feedback})` : ""} · ${c.count} matching listing${c.count === 1 ? "" : "s"}`),
            link(b.url, "Open on eBay"));
        }
      }
      if (d.history_url) body.push(el("p", {}, link(d.history_url, "Amazon price history (camelcamelcamel)")));
      const fine = d.findings.filter((f) => f.level === "ok");
      if (fine.length) body.push(el("details", {}, el("summary", {}, `Checked and fine (${fine.length})`), el("ul", {}, fine.map((f) => el("li", {}, f.text)))));
      if (d.read.length) body.push(el("details", {}, el("summary", {}, "What I read from this page"), el("ul", {}, d.read.map((t) => el("li", {}, t)))));
      body.push(el("div", { class: "actions" },
        el("button", { class: "small", onclick: () => chrome.runtime.sendMessage({ type: "open-window" }) }, "Fix details in the window"),
        el("button", { class: "small", onclick: run }, "Re-check")));
    }
    const card = open
      ? el("div", { class: "card", role: "dialog", "aria-label": "buy-check" },
          el("div", { class: "top" }, el("span", { class: "brand" }, "buy-check"), editionPicker()), ...body)
      : null;
    wrap.replaceChildren(...[card, pill(cls, label)].filter(Boolean));
  }

  let seq = 0;
  async function run() {
    const mine = ++seq;
    last = null;
    render();
    let res;
    try {
      res = await chrome.runtime.sendMessage({ type: "check", page: readPage() });
    } catch (e) {
      res = { error: "The extension was updated; reload this page." };
    }
    if (mine !== seq) return;
    last = res;
    compare = null;
    render();
    // Price comparison is slower (it asks eBay), so it fills in after the verdict.
    if (res && res.ok && res.data.verdict.key !== "none" && res.data.item.model) {
      compare = { pending: true };
      render();
      let c;
      try {
        c = await chrome.runtime.sendMessage({ type: "compare", item: res.data.item });
      } catch {
        c = { error: "The extension was updated; reload this page." };
      }
      if (mine === seq) {
        compare = c;
        render();
      }
    }
  }

  // Run once the page settles, and again when you pick another variation (Amazon
  // changes the URL without reloading).
  setTimeout(run, 800);
  let lastUrl = location.href;
  setInterval(() => {
    if (location.href !== lastUrl) {
      lastUrl = location.href;
      // Give the page time to swap in the new variation's details.
      setTimeout(run, 2000);
    }
  }, 1000);
})();
