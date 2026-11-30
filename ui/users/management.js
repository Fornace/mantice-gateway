import { durationPresets, formGroup, formToken, tokenFields } from './forms.js';

let deps;
let issueKey = null;
const byId = id => document.getElementById(id);
const options = (rows, selected, empty) => [
  `<option value="">${empty}</option>`,
  ...rows.map(row => `<option value="${deps.escape(row.id)}" ${row.id === selected ? 'selected' : ''}>${deps.escape(row.name)} · ${deps.escape(row.id)}</option>`),
].join('');
const durationOptions = selected => durationPresets.map(([label, seconds]) =>
  `<option value="${seconds}" ${Number(selected) === seconds ? 'selected' : ''}>${label}</option>`).join('');

function close(id) { byId(id)?.close(); }
function open(id) { byId(id)?.showModal(); }
function value(id, next) { byId(id).value = next ?? ''; }

export function openUser(user = null) {
  byId('userDialogTitle').textContent = user ? 'Edit user' : 'Add user';
  value('userOriginalId', user?.id);
  value('userId', user?.id);
  byId('userId').disabled = Boolean(user);
  value('userName', user?.name);
  value('userPlan', user?.plan || 'default');
  byId('userGroup').innerHTML = options(deps.groups(), user?.group_id, 'No group');
  open('userDialog');
  byId('userName').focus();
}

export function openGroup(group = null) {
  byId('groupDialogTitle').textContent = group ? 'Edit access group' : 'Add access group';
  value('groupOriginalId', group?.id);
  value('groupId', group?.id);
  byId('groupId').disabled = Boolean(group);
  value('groupName', group?.name);
  value('groupDescription', group?.description);
  value('groupModels', (group?.allowed_models || []).join(', '));
  value('groupBudget', group?.max_budget_usd || 0);
  value('groupRequestLimit', group?.request_limit || 0);
  value('groupBudgetWindow', group?.budget_window_seconds ?? 2_592_000);
  byId('groupResetField').hidden = !group;
  byId('groupResetWindow').checked = false;
  open('groupDialog');
  byId('groupName').focus();
}

export function openToken(user, token = null) {
  const fields = tokenFields(token);
  issueKey = token ? null : crypto.randomUUID();
  byId('tokenDialogTitle').textContent = token ? 'Edit key' : 'New key';
  value('tokenFingerprint', token?.fingerprint);
  byId('tokenUser').innerHTML = options(deps.users(), user?.id, 'Choose a user');
  byId('tokenUser').disabled = Boolean(token);
  Object.entries(fields).forEach(([key, next]) => {
    const input = byId(`token${key[0].toUpperCase()}${key.slice(1).replaceAll(/_([a-z])/g, (_, letter) => letter.toUpperCase())}`);
    if (!input) return;
    if (input.type === 'checkbox') input.checked = next;
    else input.value = next;
  });
  byId('tokenBudgetWindow').innerHTML = durationOptions(fields.budget_window_seconds);
  byId('tokenWindowSeconds').innerHTML = durationOptions(fields.window_seconds);
  byId('tokenResetFields').hidden = !token;
  byId('tokenResetQuotaWindow').checked = false;
  byId('tokenResetBudgetWindow').checked = false;
  byId('tokenReveal').hidden = true;
  byId('tokenReveal').textContent = '';
  byId('tokenSubmit').textContent = token ? 'Save' : 'Issue key';
  byId('tokenSubmit').disabled = false;
  open('tokenDialog');
  byId('tokenLabel').focus();
}

async function submitUser(event) {
  event.preventDefault();
  const editing = byId('userOriginalId').value;
  const body = {
    id: byId('userId').value.trim(), name: byId('userName').value.trim(),
    plan: byId('userPlan').value.trim(), group_id: byId('userGroup').value || null,
  };
  if (editing) delete body.id;
  await deps.api(editing ? `/admin/users/${encodeURIComponent(editing)}` : '/admin/users', {
    method: editing ? 'PATCH' : 'POST', body: JSON.stringify(body),
  });
  close('userDialog');
  await deps.reload(`${editing ? 'User updated' : 'User created'}.`);
}

async function submitGroup(event) {
  event.preventDefault();
  const editing = byId('groupOriginalId').value;
  const body = formGroup(event.currentTarget);
  if (editing) delete body.id;
  else delete body.reset_window;
  await deps.api(editing ? `/admin/groups/${encodeURIComponent(editing)}` : '/admin/groups', {
    method: editing ? 'PATCH' : 'POST', body: JSON.stringify(body),
  });
  close('groupDialog');
  await deps.reload(`${editing ? 'Group updated' : 'Group created'}.`);
}

async function submitToken(event) {
  event.preventDefault();
  const fingerprint = byId('tokenFingerprint').value;
  const body = formToken(event.currentTarget);
  if (fingerprint) delete body.user_id;
  const headers = {};
  if (!fingerprint) headers['idempotency-key'] = issueKey;
  byId('tokenSubmit').disabled = true;
  let result;
  try {
    result = await deps.api(fingerprint ? `/admin/tokens/${encodeURIComponent(fingerprint)}` : '/admin/tokens', {
      method: fingerprint ? 'PATCH' : 'POST', headers, body: JSON.stringify(body),
    });
  } catch (error) {
    byId('tokenSubmit').disabled = false;
    throw error;
  }
  if (!fingerprint) {
    byId('tokenReveal').hidden = false;
    byId('tokenReveal').textContent = result.token;
    byId('tokenSubmit').textContent = 'Issued';
    byId('tokenSubmit').disabled = true;
    let copied = false;
    if (navigator.clipboard) {
      try { await navigator.clipboard.writeText(result.token); copied = true; }
      catch (error) { deps.toast(`Clipboard: ${error.message}. Copy the key below.`); }
    }
    await deps.reload(copied ? 'Key copied. Save it now.' : 'Key issued. Copy it below.');
  } else {
    close('tokenDialog');
    await deps.reload('Key updated.');
  }
}

function guard(handler) {
  return async event => {
    try { await handler(event); }
    catch (error) { deps.toast(error.message); }
  };
}

export function mountManagement(nextDeps) {
  deps = nextDeps;
  byId('userForm').addEventListener('submit', guard(submitUser));
  byId('groupForm').addEventListener('submit', guard(submitGroup));
  byId('tokenForm').addEventListener('submit', guard(submitToken));
  document.querySelectorAll('[data-close-dialog]').forEach(button => button.addEventListener('click', () => close(button.dataset.closeDialog)));
  return { openUser, openGroup, openToken };
}
