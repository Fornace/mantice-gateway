import { apiCatalog, apiLabel, fetchProbe, inferredSupport, mergeSupport, recommendedFormat, runProbe, waitForProbe } from './capabilities.js';
import { chatSpec, execute, responseText } from './transport.js';
import { syncFilterSelect } from '../shared/filter-select.js';

const $ = id => document.getElementById(id);
const state = { messages: [], cards: null, support: {}, probe: null, busy: false };
const escapeHtml = value => String(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;');
const fmt = value => Number(value || 0).toLocaleString(undefined, { maximumFractionDigits: 1 });
const mode = () => $('playgroundMode')?.value || 'chat';
const model = () => mode() === 'chat' ? ($('chatModel')?.value || 'openai/default') : ($('modelSelect').value || 'openai/default');
const selectedFormat = () => mode() === 'chat' ? ($('chatApi')?.value || 'chat') : ($('apiFormat').value || 'chat');

function setStat(id, value) { if ($(id)) $(id).textContent = value; }
function renderStats(result = {}) {
  const values = {
    statLatency: result.elapsedMs ? `${fmt(result.elapsedMs)} ms` : '—',
    statTtft: result.firstTokenMs != null ? `${fmt(result.firstTokenMs)} ms` : '—',
    statTokens: result.outputTokens ? fmt(result.outputTokens) : '—',
    statSpeed: result.tokensPerSecond ? `${fmt(result.tokensPerSecond)} tok/s` : '—',
  };
  for (const [id, value] of Object.entries(values)) {
    setStat(id, value);
    setStat(`chat${id[0].toUpperCase()}${id.slice(1)}`, value);
  }
}

function renderConversation(streaming = '') {
  const messages = streaming ? [...state.messages, { role: 'assistant', content: streaming }] : state.messages;
  $('chatTranscript').innerHTML = messages.length
    ? messages.map(item => `<article class="chat-turn ${item.role}"><span>${escapeHtml(item.role)}</span><div>${escapeHtml(item.content)}</div></article>`).join('')
    : '<div class="chat-empty">No messages yet</div>';
  $('chatTranscript').scrollTop = $('chatTranscript').scrollHeight;
}

function liveRows() { return state.probe?.result?.results || state.probe?.results || []; }
function renderCapabilities() {
  const visible = apiCatalog().filter(api => ['chat', 'responses', 'anthropic'].includes(api.id));
  $('capabilityMatrix').innerHTML = visible.map(api => {
    const status = state.support[api.id] || 'unknown';
    const live = liveRows().find(row => row.api === api.id);
    const note = live ? `Verified · HTTP ${live.http_status}` : 'Model-card estimate';
    return `<div class="capability-row"><div><strong>${escapeHtml(apiLabel(api.id))}</strong></div><span class="cap-state ${status}">${status}</span><small>${escapeHtml(note)}</small></div>`;
  }).join('');
  const supported = visible.filter(api => state.support[api.id] === 'supported').length;
  $('compatibilitySummary').textContent = state.probe ? `${supported}/3 verified` : `${supported}/3 estimated`;
  $('chatApiEvidence').textContent = state.probe ? 'Verified compatibility evidence' : 'From route model cards';
  $('streamEvidence').textContent = 'First visible output depends on route';
  const option = $('chatApi').selectedOptions[0];
  if (state.support[selectedFormat()] === 'unsupported') {
    const recommended = recommendedFormat(state.support);
    $('chatApi').value = recommended;
    window.manticeToast?.(`${option?.textContent || 'Selected API'} is unsupported; using ${apiLabel(recommended)}.`);
  }
}

async function loadCapabilities() {
  if (!state.cards) state.cards = await window.manticeApi('/admin/model-cards');
  const inferred = inferredSupport(state.cards, model());
  state.probe = await fetchProbe(model()).catch(() => null);
  state.support = mergeSupport(inferred, state.probe);
  renderCapabilities();
  $('chatRouteSummary').textContent = `${model()} · ${apiLabel(selectedFormat())}`;
}

async function loadPublicModels() {
  const body = await window.manticeApi('/v1/models');
  const selected = $('chatModel').value;
  $('chatModel').innerHTML = (body.data || []).map(row => `<option value="${escapeHtml(row.id)}">${escapeHtml(row.id)}</option>`).join('');
  if ([...$('chatModel').options].some(option => option.value === selected)) $('chatModel').value = selected;
  syncFilterSelect($('chatModel'), { mono: true, placeholder: 'Filter models...', emptyText: 'No matching models' });
  await loadCapabilities();
}

function chatMessages() {
  const system = $('chatSystem').value.trim();
  return system ? [{ role: 'system', content: system }, ...state.messages] : state.messages;
}
function chatSettings() {
  return {
    maxTokens: Number($('chatMaxTokens').value),
    stream: $('chatStream').checked,
    temperature: Number($('chatTemperature').value || 0.7),
  };
}

async function sendChat() {
  if (state.busy) return;
  const prompt = $('chatInput').value.trim();
  if (!prompt) return;
  state.messages.push({ role: 'user', content: prompt });
  $('chatInput').value = '';
  renderConversation();
  state.busy = true;
  $('chatSend').disabled = true;
  $('chatPhase').textContent = 'Connecting…';
  let streamed = '';
  let streamedReasoning = '';
  try {
    const spec = chatSpec(selectedFormat(), model(), chatMessages(), chatSettings());
    const result = await execute(spec, {
      onReasoningDelta: text => {
        streamedReasoning = text;
        $('chatPhase').textContent = 'Reasoning…';
        $('output').textContent = `Reasoning\n\n${text}`;
      },
      onDelta: text => {
        streamed = text;
        $('chatPhase').textContent = 'Receiving…';
        renderConversation(text);
      },
    });
    const content = streamed || responseText(result.value);
    state.messages.push({ role: 'assistant', content });
    renderConversation(); renderStats(result);
    $('chatPhase').textContent = streamed ? 'Stream complete' : 'Complete · buffered route';
    $('responseStatus').textContent = `HTTP ${result.status}`;
    $('responseTime').textContent = `${Math.round(result.elapsedMs)} ms`;
    $('output').textContent = streamedReasoning
      ? `Reasoning\n\n${streamedReasoning}\n\nAnswer\n\n${content}`
      : content;
  } catch (error) {
    $('chatPhase').textContent = 'Error';
    $('output').textContent = error.message;
    window.manticeToast?.(error.message);
  } finally { state.busy = false; $('chatSend').disabled = false; }
}

async function probeModel() {
  $('probeModel').disabled = true;
  try {
    const run = await runProbe(model(), ['chat', 'responses', 'anthropic']);
    state.probe = await waitForProbe(run, progress => {
      $('probeModel').textContent = `Verifying ${progress.progress_current || 0}/${progress.progress_total || 3}…`;
    });
    state.support = mergeSupport(inferredSupport(state.cards, model()), state.probe);
    renderCapabilities();
    window.manticeToast?.(`Compatibility verified for ${model()}`);
  } catch (error) { window.manticeToast?.(error.message); }
  finally { $('probeModel').disabled = false; $('probeModel').textContent = 'Verify APIs'; }
}

function setMode(next) {
  $('playgroundMode').value = next;
  const chat = next === 'chat';
  $('chatWorkspace').classList.toggle('active', chat);
  $('builderWorkspace').classList.toggle('mode-hidden', chat);
  $('responseWorkspace').classList.toggle('mode-hidden', chat);
  document.querySelectorAll('[data-playground-mode]').forEach(button => {
    const active = button.dataset.playgroundMode === next;
    button.classList.toggle('active', active);
    button.setAttribute('aria-selected', String(active));
  });
  $('playgroundModeLabel').textContent = chat ? 'Conversation' : 'Raw requests, parameters & response';
}

export function mountPlayground() {
  if (!$('playgroundMode')) return;
  document.querySelectorAll('[data-playground-mode]').forEach(button => button.addEventListener('click', () => setMode(button.dataset.playgroundMode)));
  $('chatSend').addEventListener('click', sendChat);
  $('chatClear').addEventListener('click', () => { state.messages = []; renderConversation(); renderStats(); });
  $('chatInput').addEventListener('keydown', event => { if (event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); sendChat(); } });
  $('probeModel').addEventListener('click', probeModel);
  $('chatModel').addEventListener('change', loadCapabilities);
  $('chatApi').addEventListener('change', () => { renderCapabilities(); $('chatRouteSummary').textContent = `${model()} · ${apiLabel(selectedFormat())}`; });
  setMode('chat'); renderConversation(); renderStats();
  loadPublicModels().catch(error => { $('chatRouteSummary').textContent = error.message; });
}

export function unmountPlayground() { /* listeners live on playground DOM, removed with the outlet */ }
