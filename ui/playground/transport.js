const JSON_HEADERS = { 'content-type': 'application/json' };

export function usageFrom(value) {
  const usage = value?.usage || value?.usageMetadata || value?.response?.usage || {};
  const input = Number(usage.prompt_tokens ?? usage.input_tokens ?? usage.promptTokenCount ?? 0);
  const output = Number(usage.completion_tokens ?? usage.output_tokens ?? usage.candidatesTokenCount ?? 0);
  const total = Number(usage.total_tokens ?? usage.totalTokenCount ?? input + output);
  return { input, output: output || Math.max(0, total - input), total };
}

export function responseText(value) {
  if (typeof value === 'string') return value;
  if (typeof value?.output_text === 'string') return value.output_text;
  const choice = value?.choices?.[0];
  if (typeof choice?.message?.content === 'string') return choice.message.content;
  if (typeof choice?.text === 'string') return choice.text;
  if (Array.isArray(value?.content)) return value.content.map(part => part?.text || '').join('');
  if (Array.isArray(value?.output)) {
    return value.output.flatMap(item => item?.content || []).map(part => part?.text || '').join('');
  }
  return JSON.stringify(value, null, 2);
}

function eventDeltas(value, event) {
  const choice = value?.choices?.[0];
  const content = choice?.delta?.content;
  let text = '';
  if (typeof content === 'string') text = content;
  else if (typeof value?.delta === 'string') text = value.delta;
  else if (typeof value?.delta?.text === 'string') text = value.delta.text;
  else if (typeof value?.content_block?.text === 'string') text = value.content_block.text;
  else if (value?.type === 'response.output_text.delta' && typeof value.delta === 'string') text = value.delta;
  const eventReasoning = event === 'mantice.reasoning.delta'
    ? value?.delta
    : undefined;
  const reasoning = typeof choice?.delta?.reasoning_content === 'string'
    ? choice.delta.reasoning_content
    : typeof eventReasoning === 'string'
      ? eventReasoning
      : '';
  if (event === 'mantice.reasoning.delta') text = '';
  return { text, reasoning };
}

export function parseSseBlock(block) {
  const event = block.split('\n').find(line => line.startsWith('event:'))?.slice(6).trim() || '';
  const data = block.split('\n').filter(line => line.startsWith('data:')).map(line => line.slice(5).trim()).join('\n');
  if (!data || data === '[DONE]') return { event, done: data === '[DONE]', delta: '', reasoningDelta: '', value: null };
  try {
    const value = JSON.parse(data);
    const { text, reasoning } = eventDeltas(value, event);
    return { event, done: false, delta: text, reasoningDelta: reasoning, value };
  } catch (_) {
    return { event, done: false, delta: data, reasoningDelta: '', value: null };
  }
}

async function readStream(response, started, onDelta, onReasoningDelta) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '', raw = '', text = '', reasoning = '', firstTokenMs = null, usage = { input: 0, output: 0, total: 0 };
  while (true) {
    const chunk = await reader.read();
    if (chunk.done) break;
    const decoded = decoder.decode(chunk.value, { stream: true });
    raw += decoded;
    buffer += decoded.replaceAll('\r\n', '\n');
    const blocks = buffer.split('\n\n');
    buffer = blocks.pop() || '';
    for (const block of blocks) {
      const parsed = parseSseBlock(block);
      if (parsed.value) {
        const current = usageFrom(parsed.value);
        usage = { input: Math.max(usage.input, current.input), output: Math.max(usage.output, current.output), total: Math.max(usage.total, current.total) };
      }
      if (parsed.reasoningDelta) {
        if (firstTokenMs === null) firstTokenMs = performance.now() - started;
        reasoning += parsed.reasoningDelta;
        onReasoningDelta?.(reasoning);
      }
      if (parsed.delta) {
        if (firstTokenMs === null) firstTokenMs = performance.now() - started;
        text += parsed.delta;
        onDelta?.(text);
      }
    }
  }
  return { value: raw, raw, text: text || raw, reasoning, usage, firstTokenMs };
}

export async function execute(spec, { onDelta, onReasoningDelta, signal } = {}) {
  const started = performance.now();
  const response = await fetch(spec.path, {
    method: 'POST', credentials: 'same-origin', headers: JSON_HEADERS,
    body: JSON.stringify(spec.body), signal,
  });
  if (response.status === 401) {
    location.assign(`/login?next=${encodeURIComponent(location.pathname + location.search)}`);
    throw new Error('Authentication required');
  }
  const contentType = response.headers.get('content-type') || '';
  let result;
  if (contentType.includes('text/event-stream')) result = await readStream(response, started, onDelta, onReasoningDelta);
  else {
    const raw = await response.text();
    let value;
    try { value = JSON.parse(raw); } catch (_) { value = raw; }
    result = { value, raw, text: responseText(value), usage: usageFrom(value), firstTokenMs: null };
  }
  const elapsedMs = performance.now() - started;
  if (!response.ok) throw Object.assign(new Error(result.value?.error?.message || result.text || `HTTP ${response.status}`), { status: response.status, elapsedMs });
  const outputTokens = result.usage.output || Math.max(1, Math.ceil(result.text.length / 4));
  return {
    ...result, status: response.status, elapsedMs, outputTokens,
    tokensPerSecond: elapsedMs ? outputTokens * 1000 / elapsedMs : 0,
    requestId: response.headers.get('x-request-id') || response.headers.get('x-mantice-request-id') || '',
  };
}

export function chatSpec(format, model, messages, settings = {}) {
  const max = Number(settings.maxTokens);
  if (settings.maxTokens != null && settings.maxTokens !== '' && (!Number.isSafeInteger(max) || max < 0)) throw new Error('Output tokens must be a nonnegative integer or empty.');
  const limit = Number.isInteger(max) && max > 0 ? max : undefined;
  const controls = {};
  if (Number.isFinite(settings.temperature)) controls.temperature = Number(settings.temperature);
  if (format === 'anthropic') {
    const system = messages.filter(item => item.role === 'system').map(item => item.content).join('\n');
    const body = { model, ...(limit === undefined ? {} : { max_tokens: limit }), messages: messages.filter(item => item.role !== 'system'), stream: settings.stream !== false, ...controls };
    if (system) body.system = system;
    return { path: '/v1/messages', body };
  }
  if (format === 'responses') {
    return { path: '/v1/responses', body: { model, input: messages, ...(limit === undefined ? {} : { max_output_tokens: limit }), stream: settings.stream !== false, ...controls } };
  }
  return { path: '/v1/chat/completions', body: { model, messages, ...(limit === undefined ? {} : { max_tokens: limit }), stream: settings.stream !== false, ...controls } };
}
