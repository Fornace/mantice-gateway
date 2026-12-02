import { byId } from './dom.js';
import { selectedRoute } from './store.js';

export function hidePingResult() {
  const box = byId('routePingOutput');
  if (box) box.hidden = true;
}

export function showPingResult(tone, summary, detail = '') {
  const box = byId('routePingOutput');
  if (!box) return;
  box.hidden = false;
  box.dataset.tone = tone;
  box.replaceChildren();
  const copy = document.createElement('div');
  copy.className = 'ping-copy';
  const strong = document.createElement('strong');
  strong.textContent = summary;
  copy.append(strong);
  if (detail) {
    const span = document.createElement('span');
    span.textContent = detail;
    copy.append(span);
  }
  const close = document.createElement('button');
  close.type = 'button';
  close.className = 'ping-dismiss';
  close.textContent = '×';
  close.setAttribute('aria-label', 'Dismiss test output');
  close.addEventListener('click', hidePingResult);
  box.append(copy, close);
}

export async function runQuickPing() {
  const route = selectedRoute();
  const btn = byId('pingRouteButton');
  if (!route || !btn || btn.disabled) return;
  btn.disabled = true;
  showPingResult('running', `Pinging ${route.name}…`, 'Sending live request through the execution chain');
  const started = performance.now();
  try {
    const res = await fetch('/v1/chat/completions', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        model: route.name,
        messages: [{ role: 'user', content: 'Reply with OK.' }],
        max_tokens: 16,
      }),
    });
    const ms = Math.round(performance.now() - started);
    const body = await res.json().catch(() => ({}));
    if (!res.ok) {
      showPingResult('bad', `HTTP ${res.status} · ${ms} ms`, body?.error?.message || res.statusText || 'Request failed');
      return;
    }
    const content = body?.choices?.[0]?.message?.content;
    const snippet = typeof content === 'string' && content.trim()
      ? content.trim().slice(0, 120)
      : 'Empty reply';
    showPingResult('good', `200 OK · ${ms} ms`, snippet);
  } catch (error) {
    const ms = Math.round(performance.now() - started);
    showPingResult('bad', `Failed · ${ms} ms`, error.message);
  } finally {
    btn.disabled = false;
  }
}
