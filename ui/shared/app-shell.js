import { revokeSessionAndRedirect } from './session.js';
import { subscribeLiveState } from './live-state.js';
import { ICONS, iconSvg, hydrateIcons } from './icons.js';
import { openFavillaConnectModal } from './favilla-connect.js';

/* Mantice persistent shell. Mounted exactly once for the whole session.
   Owns the sidebar, mobile nav, topbar title, push connection, and session.
   The router owns the content outlet; this chrome never rebuilds on navigation. */

const NAV = [
  ['routes', 'Routes', '/routes', 'groups'],
  ['providers', 'Providers', '/providers', 'providers'],
  ['access', 'Access', '/access', 'users'],
  ['activity', 'Activity', '/activity', 'statistics'],
];

const ACTIVITY_TABS = [
  ['usage', 'Usage', '/activity'],
  ['statistics', 'Statistics', '/statistics'],
  ['playground', 'Playground', '/playground'],
  ['benchmarks', 'Benchmarks', '/benchmarks'],
];

const BRAND = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="M5 7.5 12 3l7 4.5v9L12 21l-7-4.5z"/><path d="m8.5 10 3.5 2 3.5-2M12 12v4.5"/></svg>';

const byId = id => document.getElementById(id);
const icon = name => iconSvg(name, 'nav-icon');

const navKeyFromPath = path => {
  const clean = (path || '/').split('?')[0];
  if (clean === '/' || clean === '/routes' || clean === '/groups' || clean === '/routing') return 'routes';
  if (clean === '/providers') return 'providers';
  if (clean === '/access' || clean === '/users') return 'access';
  return 'activity';
};

const activityTabFromPath = path => {
  const clean = (path || '/').split('?')[0];
  if (clean === '/statistics') return 'statistics';
  if (clean === '/playground') return 'playground';
  if (clean === '/benchmarks' || clean.startsWith('/benchmarks/')) return 'benchmarks';
  return 'usage';
};

function navLinks() {
  return NAV.map(([key, label, href, iconName]) =>
    `<a href="${href}" data-nav="${key}">${icon(iconName)}<span>${label}</span></a>`).join('');
}

function mountSidebar() {
  byId('shellSidebar').innerHTML = `
    <a class="brand" href="/"><span class="brand-mark">${BRAND}</span><span>Mantice</span></a>
    <nav class="nav" aria-label="Primary">${navLinks()}</nav>
    <div class="sidebar-foot">
      <div class="health-line"><span class="health-dot" id="healthDot"></span><span id="healthLabel">Connecting</span></div>
      <p class="health-meta" id="healthMeta"></p>
    </div>`;
}

function mountMobile() {
  byId('shellMobile').innerHTML = navLinks();
}

const duration = seconds => {
  if (!seconds) return 'just started';
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return days ? `${days}d ${hours}h` : hours ? `${hours}h ${minutes}m` : `${minutes}m`;
};

async function refreshHealth() {
  const dot = byId('healthDot');
  if (!dot) return;
  try {
    const response = await fetch('/healthz', { credentials: 'same-origin' });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const health = await response.json();
    dot.className = 'health-dot live';
    byId('healthLabel').textContent = 'Online';
    byId('healthMeta').textContent = `${health.providers} providers · up ${duration(health.uptime_seconds)}`;
  } catch (_) {
    dot.className = 'health-dot bad';
    byId('healthLabel').textContent = 'Offline';
    byId('healthMeta').textContent = '';
  }
}

function ensureSessionChrome() {
  const actions = byId('sessionActions');
  if (!actions || actions.querySelector('#sessionUser')) return;
  actions.insertAdjacentHTML('beforeend',
    '<button class="button quiet" id="connectFavillaButton" type="button" hidden>Connect Favilla</button>' +
    '<span class="user-chip" id="sessionChip" hidden>' +
    '<span class="user-avatar" id="sessionAvatar" aria-hidden="true"></span>' +
    '<span class="session-user" id="sessionUser"></span>' +
    '<button class="chip-logout" id="logoutButton" type="button" title="Log out" aria-label="Log out">' +
    iconSvg('logout', 'icon') + '</button></span>');
  byId('connectFavillaButton')?.addEventListener('click', () => openFavillaConnectModal());
  byId('logoutButton').addEventListener('click', async event => {
    const button = event.currentTarget;
    button.disabled = true;
    button.setAttribute('aria-busy', 'true');
    try {
      await revokeSessionAndRedirect(fetch, path => location.assign(path));
    } catch (error) {
      toast(error.message);
      button.disabled = false;
      button.removeAttribute('aria-busy');
      button.focus();
    }
  });
}

async function mountSession() {
  const user = byId('sessionUser');
  const logout = byId('logoutButton');
  try {
    const response = await fetch('/session/status', { credentials: 'same-origin' });
    if (!response.ok) return;
    const session = await response.json();
    if (!session.authenticated) return;
    user.textContent = session.username || '';
    byId('sessionAvatar').textContent = (session.username || '?').slice(0, 1).toUpperCase();
    byId('sessionChip').hidden = !session.username;
    const connectBtn = byId('connectFavillaButton');
    if (connectBtn) connectBtn.hidden = false;
    logout.hidden = false;
  } catch (_) { /* session display is optional */ }
}

function onRouteChange(event) {
  const { title, path } = event.detail || {};
  const currentPath = path || location.pathname;
  byId('currentTitle').textContent = title || '';
  const key = navKeyFromPath(currentPath);
  document.querySelectorAll('[data-nav]').forEach(item => {
    const active = item.dataset.nav === key;
    item.classList.toggle('active', active);
    if (active) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  });

  const view = byId('view');
  let subnav = byId('activitySubnav');
  if (key === 'activity' && view) {
    if (!subnav) {
      subnav = document.createElement('nav');
      subnav.id = 'activitySubnav';
      subnav.className = 'activity-subnav';
      subnav.setAttribute('aria-label', 'Activity views');
      view.parentElement?.insertBefore(subnav, view);
    }
    const tabKey = activityTabFromPath(currentPath);
    subnav.innerHTML = ACTIVITY_TABS.map(([k, label, href]) =>
      `<a href="${href}"${k === tabKey ? ' class="active" aria-current="page"' : ''}>${label}</a>`).join('');
  } else if (subnav) {
    subnav.remove();
  }
}

async function api(path, options = {}) {
  const response = await fetch(path, { credentials: 'same-origin', ...options });
  if (response.status === 401) {
    location.assign(`/login?next=${encodeURIComponent(location.pathname + location.search)}`);
    throw new Error('Authentication required');
  }
  const contentType = response.headers.get('content-type') || '';
  const body = contentType.includes('application/json') ? await response.json() : await response.text();
  if (!response.ok) {
    const message = body?.error?.message || body?.message || `${response.status} ${response.statusText}`;
    throw new Error(message);
  }
  return body;
}

function toast(message) {
  const node = byId('toast');
  node.textContent = message;
  node.classList.add('show');
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => node.classList.remove('show'), 3200);
}

mountSidebar();
mountMobile();
ensureSessionChrome();
hydrateIcons();
subscribeLiveState(event => {
  if (event.type === 'stream_resync' || event.type === 'routing_changed') refreshHealth();
  if (event.type === 'stream_error') {
    byId('healthDot').className = 'health-dot bad';
    byId('healthLabel').textContent = 'Reconnecting';
  }
});
mountSession();
document.addEventListener('router:change', onRouteChange);

window.manticeApi = api;
window.manticeToast = toast;
