import { state } from './store.js';
import {
  moveDeploymentToNewTier, moveDeploymentToStage, moveFallbackTo,
} from './moves.js';

const EDGE = 90;
const EDGE_SPEED = 22;
let drag = null;
let scrolling = 0;

function clearTargets() {
  document.querySelectorAll('.drop-target').forEach(node => node.classList.remove('drop-target'));
}

function removeGhost() {
  drag?.ghost?.remove();
  drag?.source?.classList.remove('dragging');
  clearTargets();
}

function ghostFor(source, x, y) {
  const fallbackHeader = source.closest('.fallback-item')?.querySelector('.stage-bar');
  const visual = source.closest('.cand') || fallbackHeader || source;
  const ghost = visual.cloneNode(true);
  ghost.removeAttribute('id');
  ghost.classList.add('drag-ghost');
  ghost.setAttribute('aria-hidden', 'true');
  ghost.style.position = 'fixed';
  ghost.style.zIndex = '100';
  ghost.style.width = `${Math.min(420, visual.offsetWidth || 280)}px`;
  ghost.style.pointerEvents = 'none';
  ghost.style.opacity = '.92';
  ghost.style.transform = 'translate(12px, 12px) rotate(1deg)';
  document.body.append(ghost);
  ghost.style.left = `${x}px`;
  ghost.style.top = `${y}px`;
  return ghost;
}

function begin(event) {
  if (state.recovering || event.button !== 0) return;
  const deploymentHandle = event.target.closest('[data-drag-deployment]:not(:disabled)');
  const fallbackHandle = event.target.closest('[data-drag-fallback]:not(:disabled)');
  const handle = deploymentHandle || fallbackHandle;
  if (!handle) return;
  event.preventDefault();
  handle.setPointerCapture(event.pointerId);
  const source = handle.closest('.cand, .fallback-item');
  source?.classList.add('dragging');
  drag = {
    pointerId: event.pointerId,
    handle,
    source,
    type: deploymentHandle ? 'deployment' : 'fallback',
    value: deploymentHandle?.dataset.dragDeployment ?? Number(fallbackHandle.dataset.dragFallback),
    ghost: ghostFor(handle, event.clientX, event.clientY),
    target: null,
  };
}

function contains(node, x, y) {
  const box = node.getBoundingClientRect();
  return x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
}

/* Geometry, not elementFromPoint: sticky chrome and the drag ghost can paint
   above the chain without swallowing its drop target. */
function targetAt(x, y) {
  if (!drag) return null;
  const selectors = drag.type === 'deployment'
    ? ['[data-priority-gap]', '[data-priority-lane]']
    : ['[data-fallback-index]'];
  for (const selector of selectors) {
    for (const node of document.querySelectorAll(selector)) {
      if (contains(node, x, y)) return node;
    }
  }
  return null;
}

/* The chain can be taller than the viewport, so a drag has to be able to reach a
   stage that is off screen: scroll while the pointer rests near an edge. */
function edgeScroll() {
  if (!drag?.edgeDelta) {
    stopEdgeScroll();
    return;
  }
  if (scrolling) return;
  scrolling = setInterval(() => {
    if (!drag) return stopEdgeScroll();
    window.scrollBy(0, drag.edgeDelta);
    const target = targetAt(drag.x, drag.y);
    if (target === drag.target) return;
    clearTargets();
    drag.target = target;
    target?.classList.add('drop-target');
  }, 16);
}

function stopEdgeScroll() {
  if (!scrolling) return;
  clearInterval(scrolling);
  scrolling = 0;
}

function move(event) {
  if (!drag || event.pointerId !== drag.pointerId) return;
  event.preventDefault();
  drag.ghost.style.left = `${event.clientX}px`;
  drag.ghost.style.top = `${event.clientY}px`;
  drag.x = event.clientX;
  drag.y = event.clientY;
  const top = event.clientY - EDGE;
  const bottom = window.innerHeight - EDGE - event.clientY;
  drag.edgeDelta = top < 0 ? Math.max(-EDGE_SPEED, top / 4)
    : bottom < 0 ? Math.min(EDGE_SPEED, -bottom / 4) : 0;
  edgeScroll();
  const target = targetAt(event.clientX, event.clientY);
  if (target === drag.target) return;
  clearTargets();
  drag.target = target;
  target?.classList.add('drop-target');
}

function finish(event, cancelled = false) {
  if (!drag || event.pointerId !== drag.pointerId) return;
  const completed = drag;
  removeGhost();
  stopEdgeScroll();
  drag = null;
  if (completed.handle.hasPointerCapture(event.pointerId)) {
    completed.handle.releasePointerCapture(event.pointerId);
  }
  if (cancelled || !completed.target) return;
  if (completed.type !== 'deployment') {
    moveFallbackTo(Number(completed.value), Number(completed.target.dataset.fallbackIndex));
    return;
  }
  const target = completed.target;
  const group = target.dataset.gapGroup
    || target.closest('[data-execution-group]')?.dataset.executionGroup;
  if (!group) return;
  if (target.dataset.priorityGap !== undefined) {
    moveDeploymentToNewTier(completed.value, group, Number(target.dataset.priorityGap));
    return;
  }
  moveDeploymentToStage(completed.value, group, Number(target.dataset.priorityLane));
}

export function bindPointerDrag(signal) {
  document.addEventListener('pointerdown', begin, { signal });
  document.addEventListener('pointermove', move, { passive: false, signal });
  document.addEventListener('pointerup', event => finish(event), { signal });
  document.addEventListener('pointercancel', event => finish(event, true), { signal });
}
