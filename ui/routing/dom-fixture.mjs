function attributeStore() {
  const store = {};
  Object.defineProperty(store, Symbol.iterator, {
    enumerable: false,
    value: function* namedNodes() {
      for (const [name, value] of Object.entries(this)) {
        if (typeof value === 'string') yield { name, value };
      }
    },
  });
  return store;
}

export class FakeNode {
  constructor(tagName = '') {
    this.nodeType = 1;
    this.tagName = String(tagName || 'div').toUpperCase();
    this.nodeName = this.tagName;
    this.attributes = attributeStore();
    this.childNodes = [];
    this.dataset = {};
    this.hidden = false;
    this.textContent = '';
    this.style = {};
    this.parentNode = null;
    this.isConnected = true;
    this.scrollTop = 0;
    this.scrollLeft = 0;
    this._className = '';
    this.classList = [];
  }

  get className() { return this._className; }
  set className(value) {
    this._className = String(value ?? '');
    this.classList = this._className.split(' ').filter(Boolean);
  }
  get firstChild() { return this.childNodes[0] ?? null; }
  get nextSibling() {
    if (!this.parentNode) return null;
    const siblings = this.parentNode.childNodes;
    return siblings[siblings.indexOf(this) + 1] ?? null;
  }
  append(...children) {
    for (const child of children.flat()) {
      child?.remove?.();
      this.childNodes.push(child);
      if (child && typeof child === 'object') child.parentNode = this;
    }
  }
  appendChild(child) { this.append(child); return child; }
  detach(child) {
    const index = this.childNodes.indexOf(child);
    if (index !== -1) this.childNodes.splice(index, 1);
    if (child && typeof child === 'object' && child.parentNode === this) child.parentNode = null;
  }
  insertBefore(child, before) {
    child?.parentNode?.detach?.(child);
    this.detach(child);
    const index = before ? this.childNodes.indexOf(before) : -1;
    if (index === -1) this.childNodes.push(child);
    else this.childNodes.splice(index, 0, child);
    if (child && typeof child === 'object') child.parentNode = this;
    return child;
  }
  moveBefore(child, before) { return this.insertBefore(child, before); }
  remove() { this.parentNode?.detach?.(this); }
  replaceChildren(...children) {
    for (const child of [...this.childNodes]) this.detach(child);
    this.append(...children);
  }
  cloneNode(deep = false) {
    const copy = new FakeNode(this.tagName.toLowerCase());
    for (const [name, value] of Object.entries(this.attributes)) copy.setAttribute(name, value);
    copy.className = this.className;
    copy.style = { ...this.style };
    copy.textContent = this.textContent;
    copy.value = this.value;
    copy.checked = this.checked;
    copy.disabled = this.disabled;
    copy.hidden = this.hidden;
    copy.tabIndex = this.tabIndex;
    if (deep) copy.append(...this.childNodes.map(child => child.cloneNode(true)));
    return copy;
  }
  setAttribute(name, value) {
    this.attributes[name] = String(value);
    if (name.startsWith('data-')) {
      const key = name.slice(5).replace(/-([a-z])/g, (_, letter) => letter.toUpperCase());
      this.dataset[key] = String(value);
    }
  }
  getAttribute(name) { return this.attributes[name] ?? null; }
  hasAttribute(name) { return Object.hasOwn(this.attributes, name); }
  removeAttribute(name) { delete this.attributes[name]; }
  matches(selector) {
    return String(selector).split(',').some(part => {
      const piece = part.trim();
      const tag = piece.match(/^[a-z][a-z0-9]*/i)?.[0]?.toUpperCase();
      if (tag && this.tagName !== tag) return false;
      const attribute = piece.match(/\[([a-z-]+)(?:="([^"]*)")?\]/i);
      if (attribute) {
        const value = this.attributes[attribute[1]];
        if (value === undefined) return false;
        if (attribute[2] !== undefined && value !== attribute[2]) return false;
      }
      return true;
    });
  }
  querySelectorAll() {
    const found = [];
    const visit = node => node.childNodes.forEach(child => {
      if (!(child instanceof FakeNode)) return;
      if (child.nodeType === 1) found.push(child);
      visit(child);
    });
    visit(this);
    return found;
  }
}

export class FakeTextNode extends FakeNode {
  constructor(text) {
    super('#text');
    this.nodeType = 3;
    this.nodeName = '#text';
    this.textContent = String(text);
    this.nodeValue = String(text);
  }
  cloneNode() { return new FakeTextNode(this.nodeValue); }
}

export function installFakeDom(ids) {
  FakeNode.ELEMENT_NODE = 1;
  FakeNode.TEXT_NODE = 3;
  globalThis.Node = FakeNode;
  const mounts = new Map(ids.map(id => [id, new FakeNode('div')]));
  globalThis.document = {
    createElement: tag => new FakeNode(tag),
    createTextNode: text => new FakeTextNode(text),
    getElementById: id => mounts.get(id) || null,
    querySelectorAll: () => [],
  };
  return mounts;
}

export function nodes(root, predicate) {
  const found = [];
  const visit = node => {
    if (!(node instanceof FakeNode)) return;
    if (predicate(node)) found.push(node);
    node.childNodes.forEach(visit);
  };
  visit(root);
  return found;
}
