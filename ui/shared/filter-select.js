/* Filterable dropdown + combobox for model and route pickers.
   Keeps native <select> / <input> as the authoritative DOM value so existing
   change handlers, forms, and reconcilers work without parallel state. */
import { iconSvg } from './icons.js';
import {
  attachGlobalClose, createPopoverShell, filterEntries, positionPopover,
  renderList, setHighlight,
} from './filter-select-popover.js';

export { filterEntries };

const isBrowser = () => typeof window !== 'undefined'
  && typeof document !== 'undefined'
  && typeof document.addEventListener === 'function';

function readSelectEntries(select) {
  const entries = [];
  for (const child of select.children || []) {
    if (child.tagName === 'OPTGROUP') {
      const group = child.label || '';
      for (const opt of child.children || []) {
        if (opt.tagName !== 'OPTION') continue;
        entries.push({ value: opt.value, label: opt.textContent || opt.value, group, disabled: Boolean(opt.disabled) });
      }
    } else if (child.tagName === 'OPTION') {
      entries.push({ value: child.value, label: child.textContent || child.value, group: '', disabled: Boolean(child.disabled) });
    }
  }
  return entries;
}

function selectedLabel(select, fallback = 'Choose...') {
  const opt = select.selectedOptions?.[0]
    || [...(select.options || [])].find(o => o.value === select.value);
  return opt ? (opt.textContent || opt.value) : (select.value || fallback);
}

let active = null;
let delegated = false;

function closeActive(restoreFocus = false) {
  if (!active) return;
  const prev = active;
  active = null;
  prev.popover.remove();
  if (prev.trigger) prev.trigger.setAttribute('aria-expanded', 'false');
  if (prev.input) prev.input.setAttribute('aria-expanded', 'false');
  prev.cleanup();
  if (restoreFocus && prev.trigger?.isConnected) prev.trigger.focus();
}

function syncTriggerText(select, trigger) {
  const label = selectedLabel(select, select.dataset.fsPlaceholder || 'Choose...');
  const span = trigger.querySelector('.fs-label');
  if (span) span.textContent = label;
  trigger.title = label;
  trigger.disabled = Boolean(select.disabled);
  const aria = select.getAttribute('aria-label');
  if (aria) trigger.setAttribute('aria-label', `${aria}: ${label}`);
}

function openForSelect(select, trigger, seed = '') {
  if (select.disabled) return;
  if (active?.select === select) return closeActive(true);
  closeActive(false);
  const mono = select.dataset.fsMono === 'true';
  const placeholder = select.dataset.fsPlaceholder || 'Filter models...';
  const emptyText = select.dataset.fsEmpty || 'No matching options';
  const { popover, search } = createPopoverShell(trigger, true, placeholder);
  trigger.setAttribute('aria-expanded', 'true');
  let rows = [];
  const pick = value => {
    const changed = select.value !== value;
    select.value = value;
    syncTriggerText(select, trigger);
    closeActive(true);
    if (changed) select.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const cleanup = attachGlobalClose(popover, trigger, false, closeActive);
  active = { select, trigger, popover, search, highlight: 0, refresh: null, cleanup };
  active.refresh = () => {
    const entries = readSelectEntries(select);
    rows = renderList(popover, entries, search.value, select.value, { mono, emptyText, onPick: pick }, active);
  };
  search.value = seed;
  active.refresh();
  search.addEventListener('input', () => active?.refresh?.());
  search.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeActive(true);
    } else if (event.key === 'ArrowDown' && rows.length) {
      event.preventDefault();
      setHighlight(rows, (active.highlight + 1) % rows.length, active);
    } else if (event.key === 'ArrowUp' && rows.length) {
      event.preventDefault();
      setHighlight(rows, (active.highlight - 1 + rows.length) % rows.length, active);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      const target = rows[active.highlight];
      if (target) pick(target.dataset.fsValue);
    } else if (event.key === 'Tab') {
      closeActive(false);
    }
  });
  search.focus();
  if (seed) search.setSelectionRange(seed.length, seed.length);
}

function ensureDelegation() {
  if (!isBrowser() || delegated) return;
  delegated = true;
  document.addEventListener('click', event => {
    const trigger = event.target.closest?.('.fs-trigger');
    if (!trigger) return;
    const select = trigger.closest('.fs-wrap')?.querySelector('select[data-filter-select]');
    if (!select) return;
    event.preventDefault();
    event.stopPropagation();
    openForSelect(select, trigger);
  });
  document.addEventListener('keydown', event => {
    const trigger = event.target.closest?.('.fs-trigger');
    if (!trigger) return;
    const select = trigger.closest('.fs-wrap')?.querySelector('select[data-filter-select]');
    if (!select || select.disabled) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp' || event.key === ' ' || event.key === 'Enter') {
      event.preventDefault();
      openForSelect(select, trigger);
    } else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      event.preventDefault();
      openForSelect(select, trigger, event.key);
    }
  });
}

function buildTrigger(select, compact, mono) {
  const trigger = document.createElement('button');
  trigger.type = 'button';
  trigger.className = `fs-trigger${compact ? ' fs-compact' : ''}${mono ? ' fs-mono' : ''}`;
  trigger.setAttribute('aria-haspopup', 'listbox');
  trigger.setAttribute('aria-expanded', 'false');
  const label = document.createElement('span');
  label.className = 'fs-label';
  const caret = document.createElement('span');
  caret.className = 'fs-caret';
  caret.innerHTML = iconSvg('chevron', 'fs-icon');
  trigger.append(label, caret);
  syncTriggerText(select, trigger);
  return trigger;
}

export function wrapFilterSelect(select, opts = {}) {
  if (!isBrowser()) return select;
  ensureDelegation();
  const { compact = false, mono = true, placeholder = 'Filter models...', emptyText = 'No matching models', className = '' } = opts;
  select.classList.add('fs-native');
  select.dataset.filterSelect = '1';
  select.dataset.fsMono = String(Boolean(mono));
  select.dataset.fsPlaceholder = placeholder;
  select.dataset.fsEmpty = emptyText;
  select.tabIndex = -1;
  select.setAttribute('aria-hidden', 'true');
  const wrap = document.createElement('span');
  wrap.className = `fs-wrap${compact ? ' fs-compact' : ''}${className ? ` ${className}` : ''}`;
  const key = select.dataset.model
    ? `model:${select.dataset.model}`
    : select.dataset.provider
      ? `provider:${select.dataset.provider}`
      : select.id || '';
  if (key) wrap.setAttribute('data-render-key', `fs:${key}`);
  wrap.append(buildTrigger(select, compact, mono), select);
  return wrap;
}

export function syncFilterSelect(select, opts = {}) {
  if (!isBrowser() || !select) return null;
  ensureDelegation();
  const existingWrap = select.parentElement?.classList.contains('fs-wrap') ? select.parentElement : null;
  if (existingWrap) {
    const trigger = existingWrap.querySelector('.fs-trigger');
    if (trigger) syncTriggerText(select, trigger);
    if (active?.select === select && active.refresh) active.refresh();
    return existingWrap;
  }
  const parent = select.parentNode;
  const next = select.nextSibling;
  const wrap = wrapFilterSelect(select, opts);
  if (parent) parent.insertBefore(wrap, next);
  return wrap;
}

const inputBindings = new WeakMap();

export function bindFilterInput(input, getOptions, opts = {}) {
  if (!isBrowser() || !input) return { refresh() {}, close() {} };
  const existing = inputBindings.get(input);
  if (existing) {
    existing.getOptions = getOptions;
    existing.refresh();
    return existing;
  }
  const { mono = true, emptyText = 'No matching models', signal } = opts;
  input.removeAttribute('list');
  input.setAttribute('role', 'combobox');
  input.setAttribute('aria-autocomplete', 'list');
  input.setAttribute('aria-expanded', 'false');
  input.classList.add('fs-combo-input');
  if (mono) input.classList.add('fs-mono');

  const api = {
    getOptions,
    refresh() {
      if (active?.input === input && active.refresh) active.refresh();
    },
    close() {
      if (active?.input === input) closeActive(false);
    },
  };

  let rows = [];
  const commit = value => {
    input.value = value;
    closeActive(false);
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const open = () => {
    if (input.disabled || input.readOnly) return;
    if (active?.input === input) return active.refresh();
    closeActive(false);
    const { popover } = createPopoverShell(input, false);
    input.setAttribute('aria-expanded', 'true');
    const cleanup = attachGlobalClose(popover, input, true, closeActive);
    active = { input, popover, highlight: 0, refresh: null, cleanup };
    active.refresh = () => {
      const list = (api.getOptions() || []).map(item => (
        typeof item === 'string' ? { value: item, label: item, group: '' } : item
      ));
      rows = renderList(
        popover, list, input.value, input.value.trim(),
        { mono, emptyText, onPick: commit, allowCustom: true }, active,
      );
      positionPopover(popover, input);
    };
    active.refresh();
  };

  const listenerOpts = signal ? { signal } : undefined;
  input.addEventListener('focus', open, listenerOpts);
  input.addEventListener('click', open, listenerOpts);
  input.addEventListener('input', () => (active?.input === input ? active.refresh() : open()), listenerOpts);
  input.addEventListener('keydown', event => {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (active?.input !== input) open();
      else if (rows.length) setHighlight(rows, (active.highlight + 1) % rows.length, active);
    } else if (event.key === 'ArrowUp' && active?.input === input && rows.length) {
      event.preventDefault();
      setHighlight(rows, (active.highlight - 1 + rows.length) % rows.length, active);
    } else if (event.key === 'Enter' && active?.input === input) {
      const target = rows[active.highlight];
      if (target && target.dataset.fsValue !== input.value.trim()) {
        event.preventDefault();
        commit(target.dataset.fsValue);
      } else {
        closeActive(false);
      }
    } else if (event.key === 'Escape' && active?.input === input) {
      event.preventDefault();
      event.stopPropagation();
      closeActive(false);
    } else if (event.key === 'Tab' && active?.input === input) {
      closeActive(false);
    }
  }, listenerOpts);
  input.closest('dialog')?.addEventListener('close', () => api.close(), listenerOpts);
  inputBindings.set(input, api);
  return api;
}
