/* Mantice client router. One persistent document; only <main id="view"> swaps.
   Page modules export: mount(root, ctx), optional update(ctx), optional unmount().
   ctx = { path, view, query, navigate }. */
import { hydrateIcons } from './icons.js';

const ROUTES = [
  {
    test: p => p === '/' || p === '/routes' || p === '/groups',
    view: () => 'groups',
    title: () => 'Routes',
    module: '/ui/groups/app.js',
    fragment: '/ui/groups/page.html',
  },
  {
    test: p => p === '/providers' || p === '/playground' || p === '/statistics',
    view: p => p.slice(1),
    title: p => (p === '/providers' ? 'Providers' : 'Activity'),
    module: '/ui/console/app.js',
    fragment: '/ui/console/page.html',
  },
  {
    test: p => p === '/routing',
    view: () => 'routing',
    title: () => 'Topology',
    module: '/ui/routing/app.js',
    fragment: '/ui/routing/page.html',
  },
  {
    test: p => p === '/access' || p === '/users',
    view: () => 'users',
    title: () => 'Access',
    module: '/ui/users/app.js',
    fragment: '/ui/users/page.html',
  },
  {
    test: p => p === '/activity' || p === '/usage',
    view: () => 'usage',
    title: () => 'Activity',
    module: '/ui/usage/app.js',
    fragment: '/ui/usage/page.html',
  },
  {
    test: p => p === '/benchmarks' || p.startsWith('/benchmarks/'),
    view: () => 'benchmarks',
    title: () => 'Activity',
    module: '/ui/benchmarks/app.js',
    fragment: '/ui/benchmarks/page.html',
  },
];

const titleCase = value => value.charAt(0).toUpperCase() + value.slice(1);
const byId = id => document.getElementById(id);
const outlet = () => byId('view');

let current = null; // { moduleUrl, module }
const fragmentCache = new Map();

function resolve(target) {
  const url = new URL(target, location.origin);
  const route = ROUTES.find(entry => entry.test(url.pathname));
  if (!route) return null;
  return {
    path: url.pathname + url.search,
    view: route.view(url.pathname),
    title: route.title(url.pathname),
    query: url.searchParams,
    module: route.module,
    fragment: route.fragment,
  };
}

async function readFragment(url) {
  if (!fragmentCache.has(url)) {
    const response = await fetch(url, { credentials: 'same-origin' });
    fragmentCache.set(url, await response.text());
  }
  return fragmentCache.get(url);
}

async function swapFragment(url) {
  const template = document.createElement('template');
  template.innerHTML = await readFragment(url);
  const root = template.content;
  const actions = root.querySelector('template#pageActions');
  const actionsHost = byId('pageActionsSlot');
  actionsHost.innerHTML = '';
  if (actions) {
    actionsHost.appendChild(actions.content.cloneNode(true));
    actions.remove();
  }
  const target = outlet();
  target.innerHTML = '';
  target.append(...root.childNodes);
  hydrateIcons(target);
  hydrateIcons(actionsHost);
}

async function mountRoute(route, ctx) {
  await swapFragment(route.fragment);
  const module = await import(route.module);
  current = { moduleUrl: route.module, module };
  await module.mount?.(outlet(), ctx);
}

async function unmountCurrent() {
  const previous = current;
  current = null;
  byId('pageActionsSlot').innerHTML = '';
  outlet().innerHTML = '';
  if (previous) try { await previous.module.unmount?.(); } catch (error) { console.error('unmount failed', error); }
}

async function render(target) {
  const route = resolve(target);
  if (!route) return false;
  const ctx = { path: route.path, view: route.view, query: route.query, navigate };
  if (current && current.moduleUrl === route.module && current.module.update) {
    await current.module.update(ctx);
  } else {
    await unmountCurrent();
    await mountRoute(route, ctx);
  }
  byId('currentTitle').textContent = route.title;
  document.dispatchEvent(new CustomEvent('router:change', { detail: { path: route.path, title: route.title } }));
  outlet().scrollTo?.({ top: 0 });
  return true;
}

export function navigate(path, { replace = false } = {}) {
  const url = path.startsWith('/') ? path : `/${path}`;
  if (url === location.pathname + location.search && !replace) return Promise.resolve(true);
  if (replace) history.replaceState({ path: url }, '', url);
  else history.pushState({ path: url }, '', url);
  return render(url);
}

function isModified(event) {
  return event.metaKey || event.ctrlKey || event.altKey || event.shiftKey;
}

document.addEventListener('click', event => {
  if (event.defaultPrevented || event.button !== 0 || isModified(event)) return;
  const link = event.target.closest('a[href]');
  if (!link || link.target === '_blank' || link.hasAttribute('download')) return;
  const href = link.getAttribute('href');
  if (!href || !href.startsWith('/') || href.startsWith('//')) return;
  if (!resolve(href)) return;
  event.preventDefault();
  navigate(href);
});

window.addEventListener('popstate', () => { render(location.pathname + location.search); });

window.manticeNavigate = navigate;
render(location.pathname + location.search).catch(error => {
  console.error('initial route failed', error);
  byId('currentTitle').textContent = 'Unavailable';
});
