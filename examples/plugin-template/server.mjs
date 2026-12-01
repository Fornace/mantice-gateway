#!/usr/bin/env node
import { createServer } from 'node:http';
import { createHash, randomBytes, randomUUID, timingSafeEqual } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const secret = process.env.MANTICE_PLUGIN_SECRET || '';
// The gateway rotates its transport secret when a native child restarts.
// Keep the demo account credential tied to persistent plugin data instead.
const dataDir = process.env.MANTICE_PLUGIN_DATA_DIR;
const credentialKey = dataDir ? await keyIn(dataDir) : secret;
async function keyIn(dir) {
  const path = join(dir, 'echo.key');
  try { await writeFile(path, randomBytes(32).toString('hex'), { mode: 0o600, flag: 'wx' }); }
  catch (error) { if (error.code !== 'EEXIST') throw error; }
  return readFile(path, 'utf8');
}
const proof = process.env.MANTICE_TEMPLATE_CODE || 'demo';
const host = process.env.HOST || '127.0.0.1';
const port = Number(process.env.PORT || 8787);
const version = process.env.PLUGIN_VERSION || '1.0.0';
const devPages = new Map([['/', 'index.html'], ['/index.html', 'index.html'], ['/mantice-repo.json', 'mantice-repo.json']]);
const type = 'template_echo';
const flows = new Map();
const manifest = {
  protocolVersion: 1, id: 'template', name: 'Echo Plugin', version,
  description: 'Echoes the last user message.', icon: '',
  capabilities: ['models', 'auth', 'quotas', 'execute', 'admin', 'ui'],
  providerTypes: [{ id: type, name: 'Echo Plugin', authMode: 'interactive',
    supportsShapes: ['openai_chat', 'openai_responses', 'anthropic_messages'] }],
};

function equal(a, b) {
  return timingSafeEqual(createHash('sha256').update(a).digest(), createHash('sha256').update(b).digest());
}
function credential(providerId) {
  return createHash('sha256').update(JSON.stringify([credentialKey, proof, providerId])).digest('hex');
}
function json(res, status, value) {
  res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
  res.end(JSON.stringify(value));
}
function error(res, status, message) { json(res, status, { error: { message } }); }
async function read(req) {
  let length = 0;
  const chunks = [];
  for await (const chunk of req) {
    length += chunk.length;
    if (length > 32 * 1024 * 1024) throw Object.assign(new Error('request is too large'), { status: 413 });
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
}
function signIn(res, input) {
  // Replace this form with a native login helper, OAuth URL or device flow.
  const now = Date.now();
  for (const [id, flow] of flows) if (flow.until < now) flows.delete(id);
  const flowId = randomUUID();
  flows.set(flowId, { providerId: input.providerId, until: now + 600000 });
  json(res, 200, { status: 'pending', mode: 'form', flowId,
    instructions: 'Enter the server’s demo code.',
    fields: [{ name: 'code', label: 'Demo code', type: 'password', required: true }] });
}
function callback(res, input) {
  const flow = flows.get(input.flowId);
  if (!flow || flow.until < Date.now() || flow.providerId !== input.providerId) return error(res, 400, 'Unknown or expired sign-in flow');
  if (!equal(String(input.fields?.code || ''), proof)) return error(res, 403, 'Incorrect code');
  flows.delete(input.flowId);
  json(res, 200, { status: 'connected', providerId: input.providerId,
    credentials: { token: credential(input.providerId) } });
}
const textOf = content => typeof content === 'string' ? content
  : Array.isArray(content) ? content.map(part => part?.text || '').join('') : '';
function lastText(request) {
  const input = request.messages || request.input;
  if (typeof input === 'string') return input;
  const last = Array.isArray(input) ? input.findLast(item => item.role === 'user') : null;
  return textOf(last?.content);
}
const chunk = (id, model, delta, reason = null) => ({
  id, object: 'chat.completion.chunk', created: Math.floor(Date.now() / 1000), model,
  choices: [{ index: 0, delta, finish_reason: reason }],
});
function sse(res, value, event = '') {
  if (!res.destroyed) res.write(`${event ? `event: ${event}\n` : ''}data: ${typeof value === 'string' ? value : JSON.stringify(value)}\n\n`);
}
async function execute(res, input) {
  const { model, shape, stream, request } = input;
  if (model !== 'echo-v1' || !manifest.providerTypes[0].supportsShapes.includes(shape)) return error(res, 400, 'Unsupported model or shape');
  const prompt = lastText(request || {});
  if (!prompt) return error(res, 400, 'Send a text message');
  // Replace echo with a companion app, spawn a CLI using argument arrays, or
  // call an upstream protocol. Do not construct shell commands from requests.
  const words = prompt.match(/\S+\s*|\s+/gu);
  const id = randomUUID().replaceAll('-', '');
  const tokens = words.length;
  const usage = { prompt_tokens: tokens, completion_tokens: tokens, total_tokens: tokens * 2 };
  const responseUsage = { input_tokens: tokens, output_tokens: tokens, total_tokens: tokens * 2 };
  const message = { id: `msg_${id}`, type: 'message', role: 'assistant', model,
    content: [{ type: 'text', text: prompt }], stop_reason: 'end_turn', stop_sequence: null,
    usage: { input_tokens: tokens, output_tokens: tokens } };
  const item = { id: `msg_${id}`, type: 'message', role: 'assistant', status: 'completed',
    content: [{ type: 'output_text', text: prompt, annotations: [] }] };
  const response = { id: `resp_${id}`, object: 'response', created_at: Math.floor(Date.now() / 1000),
    status: 'completed', model, output: [item], usage: responseUsage };
  const chatId = `chatcmpl-${id}`;
  if (!stream) {
    if (shape === 'anthropic_messages') return json(res, 200, message);
    if (shape === 'openai_responses') return json(res, 200, response);
    return json(res, 200, { id: chatId, object: 'chat.completion', model, created: Math.floor(Date.now() / 1000),
      choices: [{ index: 0, message: { role: 'assistant', content: prompt }, finish_reason: 'stop' }], usage });
  }
  res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-cache', 'x-accel-buffering': 'no' });
  let seq = 0;
  const event = (type, fields) => sse(res, { type, ...fields }, type);
  const respEvent = (type, fields) => event(type, { sequence_number: seq++, ...fields });
  const at = { item_id: item.id, output_index: 0, content_index: 0 };
  if (shape === 'anthropic_messages') {
    event('message_start', { message: { ...message, content: [], stop_reason: null, usage: { input_tokens: tokens, output_tokens: 0 } } });
    event('content_block_start', { index: 0, content_block: { type: 'text', text: '' } });
  } else if (shape === 'openai_responses') {
    respEvent('response.created', { response: { ...response, output: [], status: 'in_progress', usage: null } });
    respEvent('response.output_item.added', { output_index: 0, item: { ...item, content: [], status: 'in_progress' } });
    respEvent('response.content_part.added', { ...at, part: { type: 'output_text', text: '', annotations: [] } });
  } else sse(res, chunk(chatId, model, { role: 'assistant' }));
  for (const word of words) {
    if (res.destroyed) return;
    if (shape === 'anthropic_messages') event('content_block_delta', { index: 0, delta: { type: 'text_delta', text: word } });
    else if (shape === 'openai_responses') respEvent('response.output_text.delta', { ...at, delta: word });
    else sse(res, chunk(chatId, model, { content: word }));
    await sleep(Number(process.env.MANTICE_TEMPLATE_CHUNK_MS || 40));
  }
  if (shape === 'anthropic_messages') {
    event('content_block_stop', { index: 0 });
    event('message_delta', { delta: { stop_reason: 'end_turn', stop_sequence: null }, usage: { output_tokens: tokens } });
    event('message_stop', {});
  } else if (shape === 'openai_responses') {
    respEvent('response.output_text.done', { ...at, text: prompt });
    respEvent('response.content_part.done', { ...at, part: item.content[0] });
    respEvent('response.output_item.done', { output_index: 0, item });
    respEvent('response.completed', { response });
  } else { sse(res, { ...chunk(chatId, model, {}, 'stop'), usage }); sse(res, '[DONE]'); }
  res.end();
}

const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, 'http://plugin.local');
    const page = req.method === 'GET' && devPages.get(url.pathname);
    if (page) {
      try {
        const bytes = await readFile(new URL(`./dist/${page}`, import.meta.url));
        res.writeHead(200, { 'content-type': page.endsWith('.json') ? 'application/json' : 'text/html; charset=utf-8' });
        return res.end(bytes);
      } catch (error) {
        if (error.code !== 'ENOENT') throw error;
        return json(res, 404, { error: { message: 'Generate the repository with scripts/build-repo.mjs.' } });
      }
    }
    if (req.method === 'GET' && url.pathname === '/healthz') return json(res, 200, { status: 'ok' });
    const supplied = req.headers['x-mantice-plugin-secret'] || req.headers.authorization?.replace(/^Bearer /, '') || '';
    if (secret && !equal(String(supplied), secret)) return error(res, 401, 'Invalid plugin secret');
    switch (`${req.method} ${url.pathname}`) {
      case 'GET /v1/manifest': return json(res, 200, manifest);
      case 'GET /v1/auth/status': {
        const flow = flows.get(url.searchParams.get('flowId'));
        return json(res, 200, { status: flow?.until > Date.now() ? 'pending' : 'expired' });
      }
      case 'GET /v1/quotas': return json(res, 200, { quotas: [] });
      case 'GET /v1/admin/info': return json(res, 200, { plugin: manifest.id, version });
      case 'GET /v1/ui/badge.js':
        res.writeHead(200, { 'content-type': 'application/javascript' });
        return res.end('export const label = "Echo Plugin";\n');
    }
    if (req.method !== 'POST' || !['/v1/auth/start', '/v1/auth/callback', '/v1/auth/refresh', '/v1/models', '/v1/execute'].includes(url.pathname)) {
      return error(res, 404, 'Unknown plugin operation');
    }
    const input = await read(req);
    if (!input?.providerId || input.providerType !== type) return error(res, 400, 'Invalid provider');
    if (url.pathname === '/v1/auth/start') return signIn(res, input);
    if (url.pathname === '/v1/auth/callback') return callback(res, input);
    if (!equal(String(input.credentials?.token || ''), credential(input.providerId))) return error(res, 403, 'Sign in first');
    if (url.pathname === '/v1/auth/refresh') return json(res, 200, { credentials: { token: credential(input.providerId) } });
    if (url.pathname === '/v1/models') return json(res, 200, { models: [{ id: 'echo-v1' }] });
    if (req.headers['x-mantice-shape'] !== input.shape || req.headers['x-mantice-stream'] !== String(input.stream)) {
      return error(res, 400, 'Request envelope does not match protocol headers');
    }
    return await execute(res, input);
  } catch (e) {
    if (!res.headersSent) error(res, e.status || (e instanceof SyntaxError ? 400 : 500), e instanceof SyntaxError ? 'Invalid JSON' : 'Plugin request failed');
    else res.destroy();
  }
});
server.listen(port, host, () => console.log(`Echo Plugin listening on ${host}:${server.address().port}`));
process.on('SIGTERM', () => server.close());
