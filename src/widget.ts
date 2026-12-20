import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

import type { Meter, ProviderKind, Snapshot } from "./api";
import { h, logo } from "./dom";
import { compact, leftPct, level, pickMeter, resetLabel, until } from "./format";
import { provider } from "./providers";

interface WidgetItem {
  accountId: string;
  kind: ProviderKind;
  label: string;
  meter: string | null;
}

interface WidgetView {
  items: WidgetItem[];
  snapshots: Snapshot[];
  lightTaskbar: boolean;
  weeklyBar: boolean;
  hoverCard: boolean;
}

const root = document.getElementById("widget")!;
let view: WidgetView | null = null;
const snaps = new Map<string, Snapshot>();
let lastSize = "";

/** What one slot shows; slots are only redrawn when this changes. */
interface Look {
  text: string;
  cls: string;
  tip: string;
  fill: number | null;
  /** The weekly bar: how much of the week is left and its colour; null hides it. */
  week: { fill: number; cls: string } | null;
}

/**
 * The weekly limit to show under a slot: the tightest "Weekly…" gauge. None when
 * the slot already shows a weekly gauge, or the account has no weekly limit.
 */
function weeklyMeter(meters: Meter[], shown: Meter): Meter | null {
  if (shown.label.startsWith("Weekly")) return null;
  let best: Meter | null = null;
  for (const m of meters) {
    if (!m.label.startsWith("Weekly") || leftPct(m) === null) continue;
    if (!best || leftPct(m)! < leftPct(best)!) best = m;
  }
  return best;
}

function look(it: WidgetItem): Look {
  const snap = snaps.get(it.accountId);
  const m = snap?.usage ? pickMeter(snap.usage.meters, it.meter) : null;
  if (snap?.error && !snap.usage) return { text: "!", cls: "lvl-danger", tip: `${it.label}: ${snap.error}`, fill: null, week: null };
  if (!m) return { text: "…", cls: "lvl-muted", tip: `${it.label}: loading…`, fill: null, week: null };
  const text = compact(m);
  const lvl = level(m);
  let tip = `${it.label} · ${m.label}: ${text} left`;
  if (m.resetsAt) tip += ` · resets ${until(m.resetsAt)} (${resetLabel(m.resetsAt)})`;
  const fill = leftPct(m);
  let week: Look["week"] = null;
  const w = view?.weeklyBar && snap?.usage ? weeklyMeter(snap.usage.meters, m) : null;
  if (w) {
    week = { fill: Math.round(leftPct(w)!), cls: `wk-${level(w)}` };
    tip += ` · ${w.label}: ${compact(w)} left`;
  }
  return { text, cls: lvl === "neutral" ? "" : `lvl-${lvl}`, tip, fill: fill === null ? null : Math.round(fill), week };
}

/** The elements of one slot, kept so updates change text and colour in place. */
interface SlotEls {
  el: HTMLElement;
  num: HTMLElement;
  mini: HTMLElement;
  bar: HTMLElement;
  week: HTMLElement;
  weekBar: HTMLElement;
}

function slot(it: WidgetItem): SlotEls {
  const p = provider(it.kind);
  const num = h("span", { class: "num" });
  const bar = h("span");
  const mini = h("span", { class: "mini" }, bar);
  const weekBar = h("span");
  const week = h("span", { class: "mini week" }, weekBar);
  const el = h(
    "div",
    { class: "item" },
    h("span", { class: "icon", style: { "--accent": p.color } }, logo(it.kind, 13)),
    h("span", { class: "value" }, num, mini, week),
  );
  // Hovering (or clicking, with hover turned off) shows the full details card above this item.
  el.addEventListener("mouseenter", () => {
    if (view?.hoverCard) showCard(it, el);
  });
  el.addEventListener("click", () => {
    if (!view?.hoverCard && clicked) showCard(it, el);
  });
  return { el, num, mini, bar, week, weekBar };
}

function paint(s: SlotEls, l: Look) {
  s.el.className = `item ${l.cls}`.trim();
  s.el.setAttribute("aria-label", l.tip);
  s.num.textContent = l.text;
  // The bar keeps its space when empty so the widget never changes height.
  s.mini.style.visibility = l.fill === null ? "hidden" : "";
  s.bar.style.width = `${l.fill ?? 0}%`;
  s.week.className = `mini week ${l.week?.cls ?? ""}`.trim();
  s.week.style.visibility = l.week ? "" : "hidden";
  s.weekBar.style.width = `${l.week?.fill ?? 0}%`;
}

function showCard(it: WidgetItem, el: HTMLElement) {
  void invoke("widget_hover", { accountId: it.accountId, offsetX: el.getBoundingClientRect().left });
}

let slots: SlotEls[] = [];
let shapeKey = "";
let looksKey = "";

function render() {
  if (!view) return;
  document.documentElement.classList.toggle("light", view.lightTaskbar);
  // With the weekly bar on, every slot keeps room for it so they line up.
  root.classList.toggle("weekly", view.weeklyBar);

  // Rebuild the elements only when the chosen slots change; refreshes just repaint.
  const shape = JSON.stringify(view.items.map((i) => [i.accountId, i.kind]));
  if (shape !== shapeKey) {
    shapeKey = shape;
    looksKey = "";
    slots = view.items.map(slot);
    root.replaceChildren(
      ...(slots.length ? slots.map((s) => s.el) : [h("span", { class: "empty" }, "Quota: pick accounts in Settings")]),
    );
  }
  const looks = view.items.map(look);
  const key = JSON.stringify(looks);
  if (key === looksKey) return;
  looksKey = key;
  slots.forEach((s, i) => paint(s, looks[i]!));

  // Tell the backend how big we are so it can size and dock the window.
  const r = root.getBoundingClientRect();
  const size = `${Math.ceil(r.width)}x${Math.ceil(r.height)}`;
  if (size !== lastSize) {
    lastSize = size;
    void invoke("widget_layout", { width: r.width, height: r.height });
  }
}

function merge(s: Snapshot) {
  const cur = snaps.get(s.accountId);
  if (!cur || Date.parse(s.fetchedAt) >= Date.parse(cur.fetchedAt)) snaps.set(s.accountId, s);
}

let loadGeneration = 0;
async function load() {
  const generation = ++loadGeneration;
  const next = await invoke<WidgetView>("widget_state");
  if (generation !== loadGeneration) return;
  view = next;
  for (const s of view.snapshots) merge(s);
  render();
}

// Click opens the app (or the card, with hover off); press-and-drag moves the
// widget (its position is remembered). Right-click offers "Open app".
let down: { x: number; y: number } | null = null;
/** Set on a mouseup that was a click, not the end of a drag. */
let clicked = false;
root.addEventListener("mousedown", (e) => {
  if (e.button === 0) down = { x: e.screenX, y: e.screenY };
});
window.addEventListener("mousemove", (e) => {
  if (down && Math.hypot(e.screenX - down.x, e.screenY - down.y) > 4) {
    down = null;
    void invoke("widget_unhover");
    void getCurrentWindow().startDragging();
  }
});
window.addEventListener("mouseup", () => {
  clicked = down !== null;
  if (clicked && view?.hoverCard !== false) void invoke("widget_open_main");
  down = null;
});
document.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  void invoke("widget_menu");
});
document.documentElement.addEventListener("mouseleave", () => void invoke("widget_unhover"));

async function start() {
  await listen<Snapshot>("snapshot", (e) => {
    merge(e.payload);
    if (view?.items.some((i) => i.accountId === e.payload.accountId)) render();
  });
  await listen("widget-update", () => void load());
  await listen("settings-changed", () => void load());
  await load();
}

void start();
