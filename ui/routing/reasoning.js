/* Thinking level per destination. The UI writes one canonical knob —
   params.reasoning_effort — and the gateway translates it per model family
   (reasoning_effort / thinking / enable_thinking). Absent means "follow the
   route policy", 'off' means "do not think". For Cursor-routed grok models the
   tier lives in the model name itself (cursor-grok-4.6-high), so the knob
   rewrites that suffix instead of setting a param the proxy would ignore. */

export const ROUTE_DEFAULT = '';
export const OFF = 'off';
const GROK_TIERS = ['low', 'medium', 'high', 'low-fast', 'medium-fast'];
const EFFORT_TO_TIER = { off: 'low-fast', low: 'low', medium: 'medium', high: 'high', xhigh: 'high' };

/* Deployment on the cursor-subscription proxy whose upstream model is a grok
   family id (cursor-grok-4.6-high / cursor-grok-4.5-low-fast). */
export function isCursorGrok(deployment) {
  return deployment?.provider_id === 'cursor-subscription'
    && /(?:cursor-)?grok-\d+\.\d+/.test(deployment.upstream_model || '');
}

/* The tier suffix of a grok model name ('high', 'low-fast'), or '' when absent. */
export function grokTier(model) {
  const match = String(model || '').match(/grok-\d+\.\d+-([a-z-]+)$/);
  return match ? match[1] : '';
}

/* Sibling grok model ids for a given model name, so the model picker can offer
   every thinking tier on the cursor proxy. */
export function grokVariantModels(model) {
  const match = String(model || '').match(/(?:cursor-)?(grok-\d+\.\d+)/);
  if (!match) return [];
  return GROK_TIERS.map(tier => `cursor-${match[1]}-${tier}`);
}

/* Known grok families that work through the cursor proxy but are not advertised
   in its /v1/models, offered as suggestions when adding a cursor destination. */
export function cursorGrokSuggestions() {
  return ['grok-4.6', 'grok-4.5'].flatMap(family =>
    GROK_TIERS.map(tier => `cursor-${family}-${tier}`));
}

export function cardReasoning(cardEntry) {
  return cardEntry?.card?.reasoning || { mode: 'unknown' };
}

export function configuredEffort(deployment) {
  if (isCursorGrok(deployment)) return grokTier(deployment.upstream_model) || ROUTE_DEFAULT;
  const value = deployment?.params?.reasoning_effort;
  return typeof value === 'string' ? value : ROUTE_DEFAULT;
}

const GENERIC_EFFORTS = ['low', 'medium', 'high', 'xhigh'];

/* What the select should offer for this destination, driven by its model card.
   When a chat/hybrid model has no card metadata yet (mode === 'unknown'), still
   expose canonical effort controls so node thinking settings are never locked out. */
export function thinkingOptions(cardEntry, routeEffort, extra = {}) {
  const { allowGeneric = false, currentEffort = '' } = extra;
  const reasoning = cardReasoning(cardEntry);
  const mode = String(reasoning.mode || 'unknown');
  if (mode === 'none' && !currentEffort) return { supported: false, options: [] };
  if (mode === 'unknown' && !allowGeneric && !currentEffort) {
    return { supported: false, options: [] };
  }
  const efforts = mode === 'unknown'
    ? GENERIC_EFFORTS
    : (Array.isArray(reasoning.efforts) && reasoning.efforts.length
      ? reasoning.efforts
      : GENERIC_EFFORTS);
  const options = [{
    value: ROUTE_DEFAULT,
    label: routeEffort ? `Route · ${routeEffort}` : 'Route default',
  }];
  if (mode !== 'always_on') {
    const offValue = efforts.includes('none') ? 'none' : OFF;
    options.push({ value: offValue, label: 'Off' });
  }
  for (const effort of efforts) {
    if (effort !== 'none' && effort !== OFF && !options.some(o => o.value === effort)) {
      options.push({ value: effort, label: effort });
    }
  }
  if (currentEffort && !options.some(o => o.value === currentEffort)) {
    options.push({ value: currentEffort, label: currentEffort });
  }
  return { supported: true, options, mode };
}

export function effortLabel(deployment, cardEntry, routeEffort) {
  const configured = configuredEffort(deployment);
  if (configured === OFF) return 'off';
  if (configured) return configured;
  const fallback = routeEffort || cardReasoning(cardEntry).default_effort;
  return fallback ? `${fallback} (route)` : 'default';
}

/* Write the level into a draft deployment. Returns true when something changed. */
export function setThinkingEffort(deployment, value) {
  if (!deployment) return false;
  const next = typeof value === 'string' ? value.trim() : '';
  if (configuredEffort(deployment) === next) return false;
  const params = deployment.params && typeof deployment.params === 'object'
    ? deployment.params
    : {};
  if (next === ROUTE_DEFAULT) delete params.reasoning_effort;
  else params.reasoning_effort = next;
  deployment.params = params;
  return true;
}

/* For cursor-routed grok, translate the chosen effort back into the model-name
   tier suffix, because Cursor selects thinking from the model id. */
export function setGrokTierByEffort(deployment, value) {
  if (!isCursorGrok(deployment)) return false;
  const next = typeof value === 'string' ? value.trim() : '';
  if (configuredEffort(deployment) === next) return false;
  const tier = EFFORT_TO_TIER[next];
  if (!tier) return false;
  const family = String(deployment.upstream_model).match(/(?:cursor-)?(grok-\d+\.\d+)/)?.[1];
  if (!family) return false;
  const model = `cursor-${family}-${tier}`;
  if (model === deployment.upstream_model) return false;
  deployment.upstream_model = model;
  return true;
}
