/* Presentation helpers for the Usage page. Duration formatting and the DOM
   lookup come from ui/routing/dom.js rather than being restated here. */
import { formatDuration } from '../routing/dom.js';

export const RANGES = ['15m', '1h', '6h', '24h', '7d', 'all'];

export const RANGE_NAMES = {
  '15m': 'last 15 minutes',
  '1h': 'last hour',
  '6h': 'last 6 hours',
  '24h': 'last 24 hours',
  '7d': 'last 7 days',
  all: 'all recorded history',
};

export const escapeHtml = value => String(value ?? '')
  .replaceAll('&', '&amp;').replaceAll('<', '&lt;')
  .replaceAll('>', '&gt;').replaceAll('"', '&quot;');

export const number = value => Number(value || 0).toLocaleString(undefined, { maximumFractionDigits: 0 });

/* Spend spans six orders of magnitude here, so cents need real precision
   while four-figure totals must stay readable at a glance. */
export function usd(value) {
  const amount = Number(value || 0);
  if (amount === 0) return '$0';
  const digits = amount < 1 ? 4 : amount < 100 ? 2 : 0;
  return new Intl.NumberFormat(undefined, {
    style: 'currency', currency: 'USD',
    minimumFractionDigits: digits, maximumFractionDigits: digits,
  }).format(amount);
}

export function compactTokens(value) {
  const count = Number(value || 0);
  if (count >= 1e9) return `${(count / 1e9).toFixed(1)}B`;
  if (count >= 1e6) return `${(count / 1e6).toFixed(1)}M`;
  if (count >= 1e3) return `${(count / 1e3).toFixed(1)}k`;
  return String(count);
}

/* Countdown to a reset. Null when the provider gave us no clock, which is a
   fact worth showing rather than hiding behind a guess. */
export function until(epochSeconds) {
  if (!epochSeconds) return null;
  const seconds = Math.round(Number(epochSeconds) - Date.now() / 1000);
  return seconds <= 0 ? 'due now' : formatDuration(seconds);
}

const CLOCK = new Intl.DateTimeFormat(undefined, {
  month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
});

export const clockAt = epochSeconds =>
  (epochSeconds ? CLOCK.format(new Date(Number(epochSeconds) * 1000)) : '');

export function windowLabel(seconds) {
  if (!seconds) return 'no window';
  if (seconds % 2592000 === 0) return `${seconds / 2592000}mo window`;
  if (seconds % 604800 === 0) return `${seconds / 604800}w window`;
  if (seconds % 86400 === 0) return `${seconds / 86400}d window`;
  if (seconds % 3600 === 0) return `${seconds / 3600}h window`;
  return `${seconds}s window`;
}

export const severity = ratio => (ratio >= 1 ? 'bad' : ratio >= 0.8 ? 'warn' : '');

/* The gateway classifies every upstream refusal and ships the verdict as
   `diagnosis.action`. Tone follows that vocabulary instead of re-deriving one
   from the raw kind: anything a human must fix reads red, anything time fixes
   reads amber. An unknown action is never quietly optimistic. */
const ACTION_TONE = {
  wait_for_reset: 'warn',
  retry: 'warn',
  fix_entitlement: 'bad',
  fix_credential: 'bad',
  fix_request: 'bad',
  investigate: 'bad',
};

export const actionTone = action => ACTION_TONE[action] || 'bad';

export const ACTION_LABEL = {
  wait_for_reset: 'wait for reset',
  retry: 'retrying',
  fix_entitlement: 'needs entitlement',
  fix_credential: 'needs credential',
  fix_request: 'bad request',
  investigate: 'investigate',
};
