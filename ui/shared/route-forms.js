/* Shared route forms. One dialog component for creating and editing model
   groups and aliases, used by the routing console and the groups page.
   A route is the client-facing name: a group carries destinations, an alias
   points at a group. Availability is independent of the configured enabled bit. */
import { element, toast } from '../routing/dom.js';
import { iconSvg } from './icons.js';
import { wrapFilterSelect } from './filter-select.js';
import { createAlias, createGroup, updateAlias, updateGroup } from '../routing/mutations.js';

const MODES = ['chat', 'image', 'video', 'audio', 'embeddings', 'hybrid'];

function closeIcon() {
  const node = element('button', { className: 'icon-button', type: 'button', 'aria-label': 'Close', title: 'Close' });
  node.innerHTML = iconSvg('x');
  return node;
}

function buildDialog(title, body, submitLabel) {
  const dialog = element('dialog', { className: 'resource-form-dialog route-form', 'aria-label': title });
  const form = element('form', { method: 'dialog' });
  const header = element('header', {}, [element('h2', { text: title }), closeIcon()]);
  const footer = element('footer', {}, [
    element('button', { className: 'button', type: 'button', text: 'Cancel', 'data-cancel': true }),
    element('button', { className: 'primary', type: 'submit', text: submitLabel }),
  ]);
  form.append(header, ...body, footer);
  dialog.append(form);
  return { dialog, form };
}

function field(labelText, control) {
  return element('label', {}, [element('span', { text: labelText, className: 'field-label' }), control]);
}

function toggle(name, labelText, checked) {
  return element('label', { className: 'check-line' }, [
    element('input', { type: 'checkbox', name, checked }),
    element('span', { text: labelText }),
  ]);
}

function mountDialog({ dialog, form }) {
  document.body.append(dialog);
  dialog.showModal();
  return new Promise(resolve => {
    const finish = value => {
      dialog.remove();
      resolve(value);
    };
    form.addEventListener('click', event => {
      if (event.target.closest('[data-cancel]') || event.target.closest('.icon-button')) {
        dialog.close();
      }
    });
    dialog.addEventListener('cancel', () => dialog.close());
    dialog.addEventListener('close', () => {
      if (dialog.dataset.saved === 'true') finish(dialog.dataset.result || true);
      else finish(null);
    });
    form.addEventListener('submit', event => {
      event.preventDefault();
      if (form.dataset.busy === 'true') return;
      form.dataset.busy = 'true';
      dialog.dispatchEvent(new CustomEvent('route-form:submit', { detail: finish }));
    });
  });
}

/* Create or edit a model group. `getDraft()` returns the page's current
   authoritative draft at submit time, so a retry after a refused publish
   re-applies onto the reloaded snapshot instead of a stale object.
   `save(message)` publishes and REJECTS when the publish was refused, so the
   form stays open and success paths (selection, chaining) never run.
   Resolves with the group name once saved, or null when cancelled. */
export function openGroupForm({ getDraft, group = null, save }) {
  const editing = Boolean(group);
  const name = element('input', {
    name: 'name', required: true, autocomplete: 'off',
    pattern: '[A-Za-z0-9._\\-/]+', maxlength: '120', value: group?.name || '',
  });
  const mode = element('select', { name: 'mode' },
    MODES.map(value => element('option', { value, text: value })));
  mode.value = group?.mode || 'chat';
  const publicToggle = toggle('public', 'Public in model list', group?.public ?? true);
  const autoToggle = toggle('auto_optimize', 'Auto optimize', group?.auto_optimize || false);
  const enabledToggle = toggle('enabled', 'Enabled', group?.enabled || false);
  const note = element('p', {
    className: 'muted',
    text: editing ? 'Renaming updates destinations, aliases, and fallbacks.' : 'Add destinations to serve requests.',
  });
  const body = [
    field('Name', name),
    field('Mode', mode),
    element('div', { className: 'check-grid' }, [publicToggle, autoToggle, enabledToggle]),
    note,
  ];
  const { dialog, form } = buildDialog(editing ? `Edit ${group.name}` : 'New route', body, editing ? 'Save' : 'Create');
  const pending = mountDialog({ dialog, form });
  dialog.addEventListener('route-form:submit', async event => {
    const finish = event.detail;
    const draft = getDraft();
    const values = {
      name: name.value.trim(),
      mode: mode.value,
      enabled: enabledToggle.querySelector('input').checked,
      public: publicToggle.querySelector('input').checked,
      auto_optimize: autoToggle.querySelector('input').checked,
    };
    try {
      if (editing) {
        updateGroup(draft, group.name, values);
        await save(`${values.name} updated`);
      } else {
        createGroup(draft, values);
        await save(`${values.name} created`);
      }
      dialog.dataset.saved = 'true';
      dialog.dataset.result = values.name;
      dialog.close();
    } catch (error) {
      toast(error.message);
      delete form.dataset.busy;
    }
  });
  name.focus();
  return pending;
}

/* Create an alias, or retarget an existing one. Targets list enabled groups
   only: the gateway rejects aliases aimed at disabled groups. `save(message)`
   rejects when the publish was refused. Resolves with the alias name once
   saved, or null when cancelled. */
export function openAliasForm({ getDraft, alias = null, defaultTarget = '', save }) {
  const draft = getDraft();
  const editing = Boolean(alias);
  const name = element('input', {
    name: 'name', required: true, autocomplete: 'off',
    pattern: '[A-Za-z0-9._\\-/]+', maxlength: '120', value: alias || '',
  });
  if (editing) name.disabled = true;
  const target = element('select', { name: 'target' });
  const enabledGroups = (draft.model_groups || [])
    .filter(group => group.enabled)
    .sort((a, b) => a.name.localeCompare(b.name));
  for (const group of enabledGroups) {
    target.append(element('option', { value: group.name, text: group.name }));
  }
  const current = editing ? draft.aliases?.[alias] : defaultTarget;
  target.value = enabledGroups.some(group => group.name === current) ? current : enabledGroups[0]?.name || '';
  const targetControl = wrapFilterSelect(target, { mono: true, placeholder: 'Filter routes...', emptyText: 'No matching routes' });
  const body = [field('Name', name), field('Target route', targetControl)];
  if (!enabledGroups.length) {
    body.push(element('p', { className: 'muted', text: 'Enable a route first.' }));
  }
  const { dialog, form } = buildDialog(editing ? `Retarget ${alias}` : 'New alias', body, editing ? 'Save' : 'Create');
  form.querySelector('button[type="submit"]').disabled = !enabledGroups.length;
  const pending = mountDialog({ dialog, form });
  dialog.addEventListener('route-form:submit', async event => {
    const finish = event.detail;
    const draft = getDraft();
    try {
      if (editing) {
        updateAlias(draft, alias, target.value);
        await save(`${alias} retargeted to ${target.value}`);
      } else {
        createAlias(draft, { name: name.value.trim(), target: target.value });
        await save(`${name.value.trim()} created`);
      }
      dialog.dataset.saved = 'true';
      dialog.dataset.result = editing ? alias : name.value.trim();
      dialog.close();
    } catch (error) {
      toast(error.message);
      delete form.dataset.busy;
    }
  });
  const targetFocus = targetControl.querySelector?.('.fs-trigger') || target;
  (editing ? targetFocus : name).focus();
  return pending;
}

export function openConfirmDialog({ title, message, confirmLabel = 'Delete', onConfirm }) {
  const body = [element('p', { className: 'muted', text: message })];
  const { dialog, form } = buildDialog(title, body, confirmLabel);
  const submit = form.querySelector('button[type="submit"]');
  if (submit) submit.className = 'btn danger';
  const pending = mountDialog({ dialog, form });
  dialog.addEventListener('route-form:submit', async () => {
    try {
      await onConfirm();
      dialog.dataset.saved = 'true';
      dialog.dataset.result = 'confirmed';
      dialog.close();
    } catch (error) {
      toast(error.message || 'Action failed');
      delete form.dataset.busy;
    }
  });
  return pending;
}
