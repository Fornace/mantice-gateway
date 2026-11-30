/* One authenticated push connection shared by shell, routing and OAuth. */
const listeners = new Set();
const TYPES = [
  'request_started', 'route_plan', 'attempt_skipped', 'attempt_started',
  'attempt_finished', 'failover', 'request_finished',
  'routing_changed', 'circuits_changed', 'oauth_changed',
];
let source = null;

function dispatch(event) {
  for (const listener of listeners) {
    try { listener(event); }
    catch (error) { console.error('Live-state subscriber failed', error); }
  }
}

function open() {
  if (source) return;
  if (typeof EventSource === 'undefined') {
    dispatch({ type: 'stream_error', message: 'EventSource is unavailable' });
    return;
  }
  source = new EventSource('/admin/live-events?tail=200', { withCredentials: true });
  for (const type of TYPES) source.addEventListener(type, event => {
    try {
      const value = JSON.parse(event.data);
      dispatch({ ...value, type, id: value.id || Number(event.lastEventId) });
    } catch (error) {
      console.error('Invalid live-state event', type, error);
      dispatch({ type: 'stream_error', message: 'Invalid live-state event' });
    }
  });
  source.addEventListener('gap', () => dispatch({ type: 'stream_resync' }));
  source.onopen = () => dispatch({ type: 'stream_resync' });
  source.onerror = () => dispatch({ type: 'stream_error', message: 'Live updates reconnecting' });
}

export function subscribeLiveState(listener) {
  listeners.add(listener);
  open();
  return () => {
    listeners.delete(listener);
    if (!listeners.size) { source?.close(); source = null; }
  };
}
