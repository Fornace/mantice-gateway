import { reconcileChildren } from '../shared/reconcile.js';

export function renderInto(node, build) {
  const output = document.createElement(node.tagName);
  build(output);
  return reconcileChildren(node, output);
}

export const byId = id => document.getElementById(id);
export const all = (selector, root = document) => [...root.querySelectorAll(selector)];

export function clear(node) {
  node.replaceChildren();
  return node;
}

export function element(tag, attributes = {}, children = []) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value === undefined || value === null || value === false) continue;
    if (name === 'className') node.className = value;
    else if (name === 'text') node.textContent = String(value);
    else if (name === 'checked' || name === 'disabled' || name === 'hidden') node[name] = Boolean(value);
    else if (name === 'value') node.value = value;
    else if (name === 'tabIndex') node.tabIndex = value;
    else if (name.startsWith('data-')) node.setAttribute(name, String(value));
    else node.setAttribute(name, String(value));
  }
  const list = Array.isArray(children) ? children : [children];
  for (const child of list) {
    if (child === undefined || child === null || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

export function button(label, attributes = {}) {
  return element('button', { type: 'button', ...attributes, text: label });
}

export function loginLocation() {
  return `/login?next=${encodeURIComponent(location.pathname + location.search)}`;
}

export async function api(path, options = {}) {
  const response = await fetch(path, { credentials: 'same-origin', ...options });
  if (response.status === 401) {
    location.assign(loginLocation());
    throw new Error('Authentication required');
  }
  const contentType = response.headers.get('content-type') || '';
  const body = contentType.includes('application/json') ? await response.json() : await response.text();
  if (!response.ok) {
    const message = body?.error?.message || body?.message || `${response.status} ${response.statusText}`;
    const error = new Error(message);
    error.status = response.status;
    error.body = body;
    throw error;
  }
  return body;
}

export function setConnection(kind, label) {
  const light = byId('connectionLight');
  light.classList.toggle('live', kind === 'live');
  light.classList.toggle('error', kind === 'error');
  byId('connectionLabel').textContent = label;
}

export function toast(message) {
  const node = byId('toast');
  node.textContent = String(message);
  node.classList.add('show');
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => node.classList.remove('show'), 3600);
}

export function notice(message = '', tone = 'warn') {
  const node = byId('notice');
  node.hidden = !message;
  node.dataset.tone = tone;
  node.textContent = message;
}

const CLOCK_FORMATTER = new Intl.DateTimeFormat(undefined, {
  hour: '2-digit', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3,
});

export function formatClock(value) {
  const date = value instanceof Date ? value : new Date(Number(value) || Date.now());
  return CLOCK_FORMATTER.format(date);
}

// A ticking countdown: two units, largest first, so the field keeps its width
// while the smaller unit visibly moves.
export function formatCountdown(seconds) {
  const total = Math.max(0, Math.floor(Number(seconds) || 0));
  const d = Math.floor(total / 86400);
  const h = Math.floor((total % 86400) / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (d > 0) return `${d}d ${String(h).padStart(2, '0')}h`;
  if (h > 0) return `${h}h ${String(m).padStart(2, '0')}m`;
  if (m > 0) return `${m}m ${String(s).padStart(2, '0')}s`;
  return `${s}s`;
}

// Waits now range from a 30-second probe to a six-day quota reset, so the unit
// has to scale: "8210m" is not a number anyone reads as next Friday.
export function formatDuration(seconds) {
  const total = Math.max(0, Math.floor(Number(seconds) || 0));
  if (total < 60) return `${total}s`;
  if (total < 3600) {
    return `${Math.floor(total / 60)}m ${String(total % 60).padStart(2, '0')}s`;
  }
  if (total < 86400) {
    return `${Math.floor(total / 3600)}h ${String(Math.floor((total % 3600) / 60)).padStart(2, '0')}m`;
  }
  return `${Math.floor(total / 86400)}d ${String(Math.floor((total % 86400) / 3600)).padStart(2, '0')}h`;
}

export function formatLatency(milliseconds) {
  const value = Number(milliseconds);
  if (!Number.isFinite(value)) return '—';
  if (value < 1000) return `${Math.round(value)} ms`;
  const seconds = value / 1000;
  if (seconds < 60) return `${Math.round(seconds)} s`;
  return `${(seconds / 60).toFixed(1)} m`;
}

export function afterPaint(callback) {
  requestAnimationFrame(() => requestAnimationFrame(callback));
}

export async function apiWithTimeout(path, options = {}, timeoutMs = 8000) {
  const controller = new AbortController();
  const timer = setTimeout(
    () => controller.abort(new Error(`Routing request timed out after ${timeoutMs}ms`)),
    timeoutMs,
  );
  try {
    return await api(path, { ...options, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}
