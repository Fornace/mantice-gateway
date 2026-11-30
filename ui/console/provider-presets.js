/* Built-in provider presets for the add-provider composer.
   Each preset pre-fills the OpenAI-compatible plumbing so the only required
   input is a credential. Secrets are never baked in here; the composer stores
   an env-var NAME (resolved by the gateway at request time) by default. */

export const PROVIDER_PRESETS = [
  {
    slug: 'chutes',
    name: 'Chutes AI',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://llm.chutes.ai/v1',
    auth_kind: 'bearer',
    blurb: 'Serverless OpenAI-compatible inference. Use a cpk_ key.',
  },
  {
    slug: 'openai',
    name: 'OpenAI',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.openai.com/v1',
    auth_kind: 'bearer',
    blurb: 'GPT, embeddings, audio, and images.',
  },
  {
    slug: 'openrouter',
    name: 'OpenRouter',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://openrouter.ai/api/v1',
    auth_kind: 'bearer',
    blurb: 'Unified routing across many model vendors.',
  },
  {
    slug: 'groq',
    name: 'Groq',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.groq.com/openai/v1',
    auth_kind: 'bearer',
    blurb: 'Ultra-low-latency LPU inference.',
  },
  {
    slug: 'together',
    name: 'Together AI',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.together.xyz/v1',
    auth_kind: 'bearer',
    blurb: 'Open-source model hosting and fine-tunes.',
  },
  {
    slug: 'fireworks',
    name: 'Fireworks AI',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.fireworks.ai/inference/v1',
    auth_kind: 'bearer',
    blurb: 'High-throughput open-model serving.',
  },
  {
    slug: 'deepinfra',
    name: 'DeepInfra',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.deepinfra.com/v1/openai',
    auth_kind: 'bearer',
    blurb: 'Cost-effective open-model APIs.',
  },
  {
    slug: 'cerebras',
    name: 'Cerebras',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.cerebras.ai/v1',
    auth_kind: 'bearer',
    blurb: 'Wafer-scale fast inference.',
  },
  {
    slug: 'nebius',
    name: 'Nebius AI',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.studio.nebius.ai/v1',
    auth_kind: 'bearer',
    blurb: 'Cloud AI model serving.',
  },
  {
    slug: 'hyperbolic',
    name: 'Hyperbolic',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.hyperbolic.xyz/v1',
    auth_kind: 'bearer',
    blurb: 'GPU marketplace model APIs.',
  },
  {
    slug: 'deepseek',
    name: 'DeepSeek',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.deepseek.com/v1',
    auth_kind: 'bearer',
    blurb: 'DeepSeek chat and reasoning models.',
  },
  {
    slug: 'mistral',
    name: 'Mistral',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'https://api.mistral.ai/v1',
    auth_kind: 'bearer',
    blurb: 'Mistral and Codestral models.',
  },
  {
    slug: 'anthropic',
    name: 'Anthropic',
    kind: 'anthropic',
    protocol: 'anthropic',
    base_url: 'https://api.anthropic.com',
    auth_kind: 'anthropic_key',
    blurb: 'Claude Messages API. API key or claude setup-token.',
  },
  {
    slug: 'ollama',
    name: 'Ollama (Local)',
    kind: 'openai',
    protocol: 'openai',
    base_url: 'http://127.0.0.1:11434/v1',
    auth_kind: 'none',
    blurb: 'Local OpenAI-compatible models via Ollama.',
  },
  {
    slug: 'gemini',
    name: 'Google Gemini',
    kind: 'gemini',
    protocol: 'gemini',
    base_url: 'https://generativelanguage.googleapis.com',
    auth_kind: 'gemini_key',
    blurb: 'Gemini models (discovery via /v1beta/models).',
  },
  {
    slug: 'elevenlabs',
    name: 'ElevenLabs',
    kind: 'elevenlabs',
    protocol: 'openai',
    base_url: 'https://api.elevenlabs.io',
    auth_kind: 'elevenlabs_key',
    blurb: 'Text-to-speech with discoverable voices.',
  },
  {
    slug: 'cartesia',
    name: 'Cartesia',
    kind: 'cartesia',
    protocol: 'openai',
    base_url: 'https://api.cartesia.ai',
    auth_kind: 'bearer',
    blurb: 'Low-latency text-to-speech with discoverable voices.',
  },
];

const KEEP = '__mantice_keep__';
const KEY_FIELD = { bearer: 'api_key', anthropic_key: 'api_key', gemini_key: 'api_key', elevenlabs_key: 'api_key' };

export function isMaskedValue(value) {
  return value === KEEP;
}

export function defaultPreset() {
  return { slug: 'custom', name: 'Custom provider', kind: 'openai', protocol: 'openai', base_url: '', auth_kind: 'bearer', blurb: 'Any OpenAI-compatible endpoint.' };
}

export function slugify(value) {
  return String(value || '').toLowerCase().trim()
    .replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 48);
}

export function suggestEnvName(slug, authKind) {
  const base = slugify(slug || 'provider').replace(/-/g, '_').toUpperCase() || 'PROVIDER';
  return authKind === 'anthropic_key' ? `${base}_ANTHROPIC_API_KEY`
    : authKind === 'gemini_key' ? `${base}_GEMINI_API_KEY`
    : `${base}_API_KEY`;
}

/* Build the credential JSON the gateway stores, from the composer form.
   keepKey masks the secret field so an edit can change only the workspace. */
export function buildCredential({ authKind, credMode, envName, pasted, workspace, keepKey }) {
  if (authKind === 'none') return {};
  const field = KEY_FIELD[authKind] || 'api_key';
  const cred = {};
  if (authKind === 'anthropic_key' && workspace && workspace.trim()) cred.workspace_id = workspace.trim();
  if (credMode === 'env') return { ...cred, [`${field}_env`]: keepKey ? KEEP : envName.trim() };
  if (pasted) return { ...cred, [field]: pasted };
  if (keepKey) return { ...cred, [field]: KEEP };
  return Object.keys(cred).length ? cred : null;
}

/* Reconstruct the composer form state from a stored provider's credential. */
export function readCredential(authKind, credential) {
  const field = KEY_FIELD[authKind] || 'api_key';
  const env = credential?.[`${field}_env`];
  if (env) return { credMode: 'env', envName: env, pasted: '', workspace: credential?.workspace_id || '' };
  const inline = credential?.[field];
  return { credMode: 'paste', envName: '', pasted: inline && !isMaskedValue(inline) ? inline : '', workspace: credential?.workspace_id || '' };
}

export function providerPresets() {
  return [...PROVIDER_PRESETS, ...(globalThis.MANTICE_PLUGINS || []).flatMap(plugin => plugin.providerPresets || [])];
}

export function findPreset(slug) {
  return providerPresets().find(preset => preset.slug === slug);
}
