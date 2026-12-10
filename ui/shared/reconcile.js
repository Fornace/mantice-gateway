/* Reconcile detached render output into existing nodes. Keys belong to the
   entity/control, not its position, so cards can move between tiers intact. */
const renderedValues = new WeakMap();
const KEY_ATTRIBUTES = [
  'data-render-key', 'id', 'data-deployment-card', 'data-toggle-collapse',
  'data-select-route', 'data-select-event', 'data-think', 'data-provider',
  'data-model', 'data-weight', 'data-move-group', 'data-allow-credits',
  'data-toggle-provider', 'data-countdown', 'data-clock', 'data-bar',
  'data-edit-deployment', 'data-drag-deployment', 'data-refresh-model',
];

function key(node) {
  if (node.nodeType !== Node.ELEMENT_NODE) return null;
  for (const name of KEY_ATTRIBUTES) {
    if (node.hasAttribute(name)) return `${node.tagName}:${name}:${node.getAttribute(name)}`;
  }
  if (node.tagName === 'OPTION') return `OPTION:${node.value}`;
  if (node.tagName === 'OPTGROUP') return `OPTGROUP:${node.label}`;
  return null;
}

function entity(node) {
  return node.nodeType === Node.ELEMENT_NODE
    && (node.hasAttribute('data-render-key') || node.hasAttribute('data-deployment-card'));
}

function compatible(left, right) {
  return left.nodeType === right.nodeType && left.nodeName === right.nodeName
    && key(left) === key(right)
    && (key(right) || left.classList?.[0] === right.classList?.[0]);
}

function syncAttributes(target, source) {
  const disclosure = target.tagName === 'DETAILS';
  for (const attribute of [...target.attributes]) {
    if (disclosure && attribute.name === 'open') continue;
    if (!source.hasAttribute(attribute.name)) target.removeAttribute(attribute.name);
  }
  for (const attribute of source.attributes) {
    if (disclosure && attribute.name === 'open') continue;
    if (target.getAttribute(attribute.name) !== attribute.value) {
      target.setAttribute(attribute.name, attribute.value);
    }
  }
}

function syncControl(target, source) {
  if (!target.matches('input, select, textarea')) return;
  if (target.matches('input[type="checkbox"], input[type="radio"]')) {
    target.checked = source.checked;
  } else {
    const previous = renderedValues.get(target);
    const editing = target === document.activeElement && target.value !== previous;
    // An unchanged render must not erase a value still being edited. A newly
    // committed value is authoritative once the control is no longer focused.
    if (!editing && target.value !== source.value) target.value = source.value;
  }
  renderedValues.set(target, source.value);
}

export function reconcileChildren(root, output) {
  const pool = new Map();
  const claimed = new Set();
  const removals = [];
  const scroll = [];
  if (root.scrollTop || root.scrollLeft) scroll.push([root, root.scrollTop, root.scrollLeft]);
  for (const node of root.querySelectorAll('*')) {
    if (node.childElementCount > 0 && !(node instanceof SVGElement) && (node.scrollTop || node.scrollLeft)) {
      scroll.push([node, node.scrollTop, node.scrollLeft]);
    }
    const identity = key(node);
    if (identity && entity(node)) pool.set(identity, node);
  }

  function children(target, source) {
    const existing = [...target.childNodes];
    const existingByKey = new Map();
    for (const item of existing) {
      const k = key(item);
      if (k && !existingByKey.has(k)) existingByKey.set(k, item);
    }
    const keep = new Set();
    let cursor = target.firstChild;
    for (const desired of [...source.childNodes]) {
      const identity = key(desired);
      let node = identity && entity(desired) ? pool.get(identity) : null;
      if (node && (!compatible(node, desired) || claimed.has(node))) node = null;
      if (!node && identity) {
        const direct = existingByKey.get(identity);
        if (direct && !claimed.has(direct) && compatible(direct, desired)) node = direct;
      }
      if (!node) {
        node = existing.find(item => !claimed.has(item) && compatible(item, desired));
      }
      if (!node) {
        node = desired.cloneNode(false);
        if (identity && entity(desired)) pool.set(identity, node);
      }
      claimed.add(node);
      keep.add(node);
      if (node !== cursor) {
        if (node.isConnected && target.isConnected && target.moveBefore) {
          target.moveBefore(node, cursor);
        } else {
          target.insertBefore(node, cursor);
        }
      }
      cursor = node.nextSibling;
      if (node.nodeType === Node.ELEMENT_NODE) {
        syncAttributes(node, desired);
        children(node, desired);
        syncControl(node, desired);
      } else if (node.nodeValue !== desired.nodeValue) {
        node.nodeValue = desired.nodeValue;
      }
    }
    // Wait until every keyed entity has reached its destination before removing
    // obsolete parents. Otherwise a cross-tier move detaches a focused card.
    removals.push(...existing.filter(node => !keep.has(node)).map(node => [target, node]));
  }

  children(root, output);
  for (const [parent, node] of removals) {
    if (node.parentNode === parent && !claimed.has(node)) node.remove();
  }
  for (const [node, top, left] of scroll) {
    if (node.isConnected) { node.scrollTop = top; node.scrollLeft = left; }
  }
  return root;
}
