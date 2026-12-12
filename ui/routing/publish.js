/* Publishing the routing draft: one coalescing queue that publishes the
   latest draft to /admin/routing/reset and, when the server refuses, reloads
   the authoritative snapshot instead of keeping a refused change on screen. */
import { apiWithTimeout, notice, toast } from './dom.js';
import {
  state, cloneRouting, rebuildRoutes, restoreRoutingSnapshot, markDirty, validateDraft,
  createCoalescingSaveQueue, emit,
} from './store.js';

const RECOVERY_TIMEOUT_MS = 5000;

async function recoverServerSnapshot(error) {
  // Only a revision clash is a conflict. Every other refusal carries a reason
  // from the server -- a host deny-list rejection, a validation failure -- and
  // saying "changed elsewhere" for those sent the operator looking for a rival
  // editor that does not exist while the real reason went unread.
  const conflict = error.status === 409;
  console.warn('[routing] Recovering authoritative snapshot, conflict:', conflict, 'error:', error.message);
  state.recovering = true;
  state.saveStatus = conflict ? 'conflict' : 'error';
  state.saveMessage = conflict
    ? 'Another editor published first. Loading its routing snapshot…'
    : 'Save failed. Checking the authoritative routing snapshot…';
  emit('render');
  let recovered = false;
  try {
    restoreRoutingSnapshot(await apiWithTimeout('/admin/routing', {}, RECOVERY_TIMEOUT_MS));
    recovered = true;
  } catch (_) {
    restoreRoutingSnapshot(state.routing);
  }
  state.recovering = false;
  state.saveStatus = conflict ? 'conflict' : 'error';
  state.saveMessage = recovered
    ? conflict
      ? 'Routing changed elsewhere; showing the server version.'
      : `Change not kept: ${error.message}`
    : 'Save outcome unknown; refresh before editing.';
  notice(state.saveMessage);
  // The edit is gone at this point. Say so in the toast as well: the notice
  // line alone let a discarded change read as a successful one, because the
  // action that started the publish had already announced itself.
  toast(state.saveMessage);
  emit('render');
}

async function publishLatest() {
  if (!state.dirty) return true;
  const validation = validateDraft();
  if (validation) {
    restoreRoutingSnapshot(state.routing);
    state.saveStatus = 'error';
    state.saveMessage = validation;
    emit('render');
    return false;
  }
  const snapshot = cloneRouting(state.draft);
  state.saving = true;
  state.saveStatus = 'saving';
  state.saveMessage = 'Publishing the latest routing change…';
  emit('render');
  const payload = { ...snapshot, if_revision: state.routing.revision };
  console.log('[routing] Publishing draft to /admin/routing/reset, if_revision:', state.routing.revision);
  try {
    const result = await apiWithTimeout('/admin/routing/reset', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    console.log('[routing] Publish successful, new revision:', result.revision);
    state.routing = { ...snapshot, revision: result.revision };
    if (!saveQueue.hasPending()) {
      state.draft = cloneRouting(state.routing);
      state.dirty = false;
      state.saveStatus = 'saved';
      state.saveMessage = 'All changes live.';
      toast('Routing published.');
    }
    rebuildRoutes();
    notice('');
    // Refresh deployment-keyed cards after commit, preserving a successful save.
    try {
      const cards = await apiWithTimeout('/admin/model-cards');
      if (!Array.isArray(cards?.data)) throw new Error('Invalid model-card response');
      state.modelCards = new Map(cards.data.map(row => [row.deployment_id, row]));
    } catch (error) {
      notice(`Routing published; model controls could not refresh: ${error.message}`);
      toast(`Routing published; model controls could not refresh: ${error.message}`);
    }
  } catch (error) {
    await recoverServerSnapshot(error);
    return false;
  } finally {
    state.saving = false;
    emit('render');
  }
  return true;
}

const saveQueue = createCoalescingSaveQueue(publishLatest);

export function requestRoutingSave() {
  saveQueue.request();
}

/* Convenience wrapper for one-shot mutations: render, schedule, and wait.
   Rejects when the publish was refused, so form flows never mistake a
   discarded change for a saved one. */
export async function publishDraft() {
  // markDirty dispatches save-requested synchronously. Wait for that save
  // rather than queuing the same mutation a second time.
  markDirty();
  await saveQueue.whenIdle();
  if (state.saveStatus === 'error' || state.saveStatus === 'conflict') {
    throw new Error(state.saveMessage);
  }
}
