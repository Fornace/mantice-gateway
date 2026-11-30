const API_LABELS = {
  chat: 'Chat Completions', responses: 'Responses', anthropic: 'Anthropic Messages',
  completions: 'Legacy Completions', embeddings: 'Embeddings', image: 'Image generation',
  speech: 'Text to speech', transcription: 'Transcription', image_edit: 'Image edits',
};

export const PROBE_STATES = Object.freeze({ supported: 'supported', unsupported: 'unsupported', unknown: 'unknown' });

export function apiCatalog() {
  return [
    { id: 'chat', path: '/v1/chat/completions', family: 'text' },
    { id: 'responses', path: '/v1/responses', family: 'text' },
    { id: 'anthropic', path: '/v1/messages', family: 'text' },
    { id: 'completions', path: '/v1/completions', family: 'text' },
    { id: 'embeddings', path: '/v1/embeddings', family: 'embedding' },
    { id: 'image', path: '/v1/images/generations', family: 'image' },
    { id: 'speech', path: '/v1/audio/speech', family: 'audio' },
    { id: 'transcription', path: '/v1/audio/transcriptions', family: 'audio', intrusive: true },
    { id: 'image_edit', path: '/v1/images/edits', family: 'image', intrusive: true },
  ];
}

export function apiLabel(id) { return API_LABELS[id] || id; }

function capability(card, name) {
  const value = card?.card?.capabilities?.[name];
  return typeof value === 'boolean' ? value : null;
}

export function inferredSupport(cards, model) {
  const rows = (cards?.data || []).filter(row => row.model_group === model || row.upstream_model === model);
  if (!rows.length) return Object.fromEntries(apiCatalog().map(api => [api.id, PROBE_STATES.unknown]));
  const supports = name => rows.some(row => capability(row, name) === true);
  const onlyFalse = name => rows.every(row => capability(row, name) === false);
  const result = Object.fromEntries(apiCatalog().map(api => [api.id, PROBE_STATES.unknown]));
  for (const id of ['chat', 'responses', 'anthropic', 'completions']) result[id] = PROBE_STATES.supported;
  result.embeddings = PROBE_STATES.unknown;
  result.image = supports('image_generation') ? PROBE_STATES.supported : onlyFalse('image_generation') ? PROBE_STATES.unsupported : PROBE_STATES.unknown;
  result.speech = supports('audio_output') ? PROBE_STATES.supported : onlyFalse('audio_output') ? PROBE_STATES.unsupported : PROBE_STATES.unknown;
  result.transcription = supports('audio_input') ? PROBE_STATES.supported : onlyFalse('audio_input') ? PROBE_STATES.unsupported : PROBE_STATES.unknown;
  return result;
}

export function recommendedFormat(support) {
  return ['responses', 'chat', 'anthropic', 'completions'].find(id => support[id] === PROBE_STATES.supported) || 'chat';
}

export async function fetchProbe(model) {
  const body = await fetch('/admin/benchmarks/runs', { credentials: 'same-origin' }).then(response => {
    if (!response.ok) throw new Error(`Benchmark inventory returned ${response.status}`);
    return response.json();
  });
  return (body.data || []).find(run => run.suite === 'api-compatibility' && run.model === model && run.status === 'succeeded') || null;
}

export async function runProbe(model, apiIds = []) {
  const response = await fetch('/admin/benchmarks/runs', {
    method: 'POST', credentials: 'same-origin', headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ suite: 'api-compatibility', model, apis: apiIds }),
  });
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body?.error?.message || `Probe failed with ${response.status}`);
  return body;
}

export async function waitForProbe(run, onProgress) {
  let current = run;
  while (!['succeeded', 'failed'].includes(current.status)) {
    onProgress?.(current);
    await new Promise(resolve => setTimeout(resolve, 600));
    const response = await fetch(`/admin/benchmarks/runs/${encodeURIComponent(current.id)}`, { credentials: 'same-origin' });
    if (!response.ok) throw new Error(`Probe status returned ${response.status}`);
    current = await response.json();
  }
  onProgress?.(current);
  if (current.status === 'failed') throw new Error(current.error || 'Compatibility probe failed');
  return current;
}

export function mergeSupport(inferred, probe) {
  const merged = { ...inferred };
  for (const row of probe?.result?.results || probe?.results || []) merged[row.api] = row.status || PROBE_STATES.unknown;
  return merged;
}
