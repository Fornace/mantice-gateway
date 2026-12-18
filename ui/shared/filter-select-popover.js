/* Popover rendering, ranking filter, positioning, and dismiss management
   for filterable <select> and <input> pickers. */
import { iconSvg } from './icons.js';

export function filterEntries(entries, query) {
  const raw = String(query || '').trim().toLowerCase();
  if (!raw) return entries.map((entry, index) => ({ ...entry, _rank: 0, _index: index }));
  const tokens = raw.split(/\s+/).filter(Boolean);
  const matched = [];
  entries.forEach((entry, index) => {
    const val = String(entry.value || '').toLowerCase();
    const lbl = String(entry.label || entry.value || '').toLowerCase();
    const grp = String(entry.group || '').toLowerCase();
    const hay = `${lbl} ${val} ${grp}`;
    if (!tokens.every(token => hay.includes(token))) return;
    let rank = 3;
    if (val === raw || lbl === raw) rank = 0;
    else if (val.startsWith(raw) || lbl.startsWith(raw)) rank = 1;
    else if (val.includes(raw) || lbl.includes(raw)) rank = 2;
    matched.push({ ...entry, _rank: rank, _index: index });
  });
  matched.sort((a, b) => a._rank - b._rank || a._index - b._index);
  return matched;
}

export function positionPopover(popover, anchor) {
  const rect = anchor.getBoundingClientRect();
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const minW = Math.max(rect.width, 240);
  const maxW = Math.min(Math.max(minW, 340), vw - 16);
  popover.style.minWidth = `${Math.round(minW)}px`;
  popover.style.maxWidth = `${Math.round(maxW)}px`;
  const spaceBelow = vh - rect.bottom - 12;
  const spaceAbove = rect.top - 12;
  const openUp = spaceBelow < 220 && spaceAbove > spaceBelow;
  const maxList = Math.max(120, Math.min(300, (openUp ? spaceAbove : spaceBelow) - 52));
  const list = popover.querySelector('.fs-list');
  if (list) list.style.maxHeight = `${Math.round(maxList)}px`;
  let left = rect.left;
  if (left + maxW > vw - 8) left = Math.max(8, vw - maxW - 8);
  popover.style.left = `${Math.round(left)}px`;
  if (openUp) {
    popover.style.top = 'auto';
    popover.style.bottom = `${Math.round(vh - rect.top + 4)}px`;
  } else {
    popover.style.bottom = 'auto';
    popover.style.top = `${Math.round(rect.bottom + 4)}px`;
  }
}

export function setHighlight(rows, index, state) {
  rows.forEach((row, i) => row.classList.toggle('is-active', i === index));
  const target = rows[index];
  if (target) target.scrollIntoView({ block: 'nearest' });
  if (state) state.highlight = index;
}

export function renderList(popover, entries, query, currentValue, opts, state) {
  const { mono, emptyText, onPick, allowCustom = false } = opts;
  const list = popover.querySelector('.fs-list');
  const filtered = filterEntries(entries, query);
  const trimmed = String(query || '').trim();
  const grouped = !trimmed && filtered.some(e => e.group);
  list.replaceChildren();
  const selectable = [];
  let lastGroup = null;
  for (const item of filtered) {
    if (grouped && item.group && item.group !== lastGroup) {
      lastGroup = item.group;
      const head = document.createElement('div');
      head.className = 'fs-group';
      head.textContent = item.group;
      list.append(head);
    }
    const row = document.createElement('button');
    row.type = 'button';
    row.className = `fs-option${mono ? ' fs-mono' : ''}${item.value === currentValue ? ' is-selected' : ''}`;
    row.setAttribute('role', 'option');
    row.setAttribute('aria-selected', String(item.value === currentValue));
    row.dataset.fsValue = item.value;
    if (item.disabled) row.disabled = true;
    const label = document.createElement('span');
    label.className = 'fs-opt-label';
    label.textContent = item.label;
    row.append(label);
    if (item.group && trimmed) {
      const meta = document.createElement('span');
      meta.className = 'fs-opt-meta';
      meta.textContent = item.group;
      row.append(meta);
    }
    if (item.value === currentValue) {
      const mark = document.createElement('span');
      mark.className = 'fs-opt-check';
      mark.innerHTML = iconSvg('check', 'fs-icon');
      row.append(mark);
    }
    row.addEventListener('mousedown', e => e.preventDefault());
    row.addEventListener('click', () => {
      if (!item.disabled) onPick(item.value);
    });
    list.append(row);
    if (!item.disabled) selectable.push(row);
  }
  if (!selectable.length) {
    const empty = document.createElement('div');
    empty.className = 'fs-empty';
    empty.textContent = allowCustom && trimmed ? `Use "${trimmed}"` : emptyText;
    list.append(empty);
  }
  const activeIdx = Math.max(0, selectable.findIndex(r => r.dataset.fsValue === currentValue));
  setHighlight(selectable, selectable.length ? activeIdx : -1, state);
  return selectable;
}

export function createPopoverShell(anchor, withSearch, placeholder) {
  const host = anchor.closest('dialog') || document.body;
  const popover = document.createElement('div');
  popover.className = 'fs-popover';
  let search = null;
  if (withSearch) {
    const bar = document.createElement('div');
    bar.className = 'fs-search-wrap';
    bar.innerHTML = iconSvg('search', 'fs-search-icon');
    search = document.createElement('input');
    search.type = 'search';
    search.className = 'fs-search';
    search.placeholder = placeholder || 'Filter...';
    search.setAttribute('aria-label', placeholder || 'Filter options');
    search.autocomplete = 'off';
    search.spellcheck = false;
    bar.append(search);
    popover.append(bar);
  }
  const list = document.createElement('div');
  list.className = 'fs-list';
  list.setAttribute('role', 'listbox');
  popover.append(list);
  host.append(popover);
  positionPopover(popover, anchor);
  return { popover, search, list };
}

export function attachGlobalClose(popover, anchor, isInputMode, onClose) {
  const onPointer = event => {
    if (popover.contains(event.target) || anchor.contains(event.target)) return;
    onClose(false);
  };
  const onScroll = event => {
    if (popover.contains(event.target)) return;
    if (isInputMode && anchor.isConnected) positionPopover(popover, anchor);
    else onClose(false);
  };
  const onResize = () => {
    if (anchor.isConnected) positionPopover(popover, anchor);
    else onClose(false);
  };
  document.addEventListener('pointerdown', onPointer, true);
  window.addEventListener('scroll', onScroll, true);
  window.addEventListener('resize', onResize);
  return () => {
    document.removeEventListener('pointerdown', onPointer, true);
    window.removeEventListener('scroll', onScroll, true);
    window.removeEventListener('resize', onResize);
  };
}
