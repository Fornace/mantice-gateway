const SECONDS_PER_DAY = 86_400;

export const durationPresets = [
  ['1 hour', 3_600], ['1 day', SECONDS_PER_DAY], ['7 days', 7 * SECONDS_PER_DAY],
  ['30 days', 30 * SECONDS_PER_DAY], ['Unlimited', 0],
];

export function parseModels(value) {
  return String(value || '').split(',').map(model => model.trim()).filter(Boolean);
}

export function formToken(form) {
  const fields = Object.fromEntries(new FormData(form));
  return {
    user_id: fields.user_id,
    label: fields.label.trim(),
    allowed_models: parseModels(fields.allowed_models),
    request_limit: Number(fields.request_limit || 0),
    token_limit: Number(fields.token_limit || 0),
    window_seconds: Number(fields.window_seconds || 0),
    max_budget_usd: Number(fields.max_budget_usd || 0),
    budget_window_seconds: Number(fields.budget_window_seconds || 0),
    expires_at: fields.expires_at ? Math.floor(new Date(fields.expires_at).getTime() / 1000) : 0,
    enabled: form.elements.enabled.checked,
    reset_quota_window: form.elements.reset_quota_window?.checked || false,
    reset_budget_window: form.elements.reset_budget_window?.checked || false,
  };
}

export function formGroup(form) {
  const fields = Object.fromEntries(new FormData(form));
  return {
    id: fields.id?.trim(),
    name: fields.name.trim(),
    description: fields.description.trim(),
    allowed_models: parseModels(fields.allowed_models),
    max_budget_usd: Number(fields.max_budget_usd || 0),
    budget_window_seconds: Number(fields.budget_window_seconds || 0),
    request_limit: Number(fields.request_limit || 0),
    reset_window: form.elements.reset_window?.checked || false,
  };
}

export function localDateTime(timestamp) {
  if (!timestamp) return '';
  const date = new Date(timestamp * 1000);
  const shifted = new Date(date.getTime() - date.getTimezoneOffset() * 60_000);
  return shifted.toISOString().slice(0, 16);
}

export function tokenFields(token = null) {
  token ||= {};
  return {
    label: token.label || '',
    allowed_models: (token.allowed_models || []).join(', '),
    request_limit: token.request_limit || 0,
    token_limit: token.token_limit || 0,
    window_seconds: token.window_seconds || 2_592_000,
    max_budget_usd: token.max_budget_usd || 0,
    budget_window_seconds: token.budget_window_seconds || 0,
    expires_at: localDateTime(token.expires_at),
    enabled: token.enabled !== false,
  };
}
