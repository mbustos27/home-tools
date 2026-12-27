"use strict";
// Talks to buy-check on this PC only (127.0.0.1). Never contacts any store.

const PORTS = { personal: 8772, business: 8773 };

async function edition() {
  const { edition } = await chrome.storage.local.get("edition");
  return edition === "business" ? "business" : "personal";
}

async function post(path, body) {
  const ed = await edition();
  const url = `http://127.0.0.1:${PORTS[ed]}${path}`;
  let r;
  try {
    r = await fetch(url, {
      method: "POST",
      headers: { "X-Buy-Check": "1", "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  } catch {
    return { offline: true, edition: ed };
  }
  let data = {};
  try { data = await r.json(); } catch { /* keep {} */ }
  if (r.ok) return { ok: true, edition: ed, data };
  if (data.pair) return { pair: true, edition: ed };
  return { error: data.error || `buy-check replied ${r.status}`, edition: ed };
}

async function openWindow() {
  const ed = await edition();
  chrome.tabs.create({ url: `http://127.0.0.1:${PORTS[ed]}/` });
}

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  // Only this extension's own content script talks to it.
  if (sender.id !== chrome.runtime.id) return false;
  if (msg && msg.type === "check") {
    post("/api/page-check", { page: msg.page }).then(reply);
    return true;
  }
  if (msg && msg.type === "compare") {
    post("/api/page-compare", { item: msg.item }).then(reply);
    return true;
  }
  if (msg && msg.type === "open-window") {
    openWindow();
    return false;
  }
  if (msg && msg.type === "set-edition") {
    chrome.storage.local.set({ edition: msg.edition === "business" ? "business" : "personal" }).then(() => reply({ ok: true }));
    return true;
  }
  return false;
});

chrome.action.onClicked.addListener(openWindow);
