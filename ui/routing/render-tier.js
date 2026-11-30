/* One priority tier: the band of candidates that run together. A tier holding a
   single candidate reads as one dense line; a tier holding several shows them
   side by side above a bar of how the weights actually split live traffic. */
import { button, element } from './dom.js';
import { deploymentHealth, providerFor } from './store.js';
import { groupTiers } from './priorities.js';
import { candidateCard } from './render-chain.js';

const SEGMENT_TONES = ['cyan', 'mint', 'violet', 'warn'];

function eligible(candidate) {
  return candidate.enabled && deploymentHealth(candidate).eligible;
}

/* Live traffic split inside the tier: weights only count for candidates that can
   actually take a request right now. */
export function tierShares(tier) {
  const active = tier.candidates.filter(eligible);
  const total = active.reduce((sum, item) => sum + Math.max(1, Number(item.weight) || 1), 0);
  const shares = new Map();
  for (const candidate of tier.candidates) {
    const weight = Math.max(1, Number(candidate.weight) || 1);
    shares.set(candidate.id, eligible(candidate) && total ? weight / total : 0);
  }
  return shares;
}

const percent = value => `${Math.round(value * 100)}%`;

/* One tone per candidate taking traffic, shared by its split segment and the
   accent edge of its card, so the bar reads as a legend for the cards below it. */
function toneMap(tier, shares) {
  const tones = new Map();
  let index = 0;
  for (const candidate of tier.candidates) {
    if (!shares.get(candidate.id)) continue;
    tones.set(candidate.id, SEGMENT_TONES[index % SEGMENT_TONES.length]);
    index += 1;
  }
  return tones;
}

function splitBar(tier, shares, tones) {
  const bar = element('div', {
    className: 'tier-split',
    role: 'img',
    'aria-label': `Traffic split: ${tier.candidates
      .map(item => `${providerFor(item)?.name || item.provider_id} ${percent(shares.get(item.id))}`)
      .join(', ')}`,
  });
  for (const candidate of tier.candidates) {
    const share = shares.get(candidate.id);
    if (!share) continue;
    const segment = element('span', {
      className: `split-piece ${tones.get(candidate.id)}`,
      title: `${providerFor(candidate)?.name || candidate.provider_id} · weight ${candidate.weight} · ${percent(share)}`,
    }, element('span', { className: 'split-label', text: percent(share) }));
    segment.style.width = `${(share * 100).toFixed(2)}%`;
    bar.append(segment);
  }
  const excluded = tier.candidates.filter(item => !shares.get(item.id));
  if (excluded.length) {
    bar.append(element('span', {
      className: 'split-piece excluded',
      text: `${excluded.length} taking no traffic`,
      title: excluded.map(item => `${item.upstream_model}: ${deploymentHealth(item).label}`).join(' · '),
    }));
  }
  return bar;
}

export function tierGap(group, index, label, blocked) {
  const gap = element('div', {
    className: 'tier-gap',
    'data-render-key': `gap:${group}:${index}`,
    'data-priority-gap': index,
    'data-gap-group': group,
  });
  gap.append(button(label, {
    className: 'gap-add',
    'data-insert-tier': `${group}:${index}`,
    'aria-label': `Add a destination as a new tier at position ${index + 1} of ${group}`,
    title: 'Insert a new tier here — or drop a destination on this line to move it here',
    disabled: blocked,
  }));
  return gap;
}

/* Said once, where it adds something: the stage copy already explains that tiers
   run top to bottom, so every sequential tier repeating it is noise. */
function tierNote(tier, index, parallel) {
  if (!tier) return 'No destinations in this group yet';
  if (parallel) return `${tier.candidates.length} in parallel · split by weight`;
  return index === 0 ? 'runs first' : '';
}

export function tierBand(stage, tier, index, tierCount, context) {
  const parallel = Boolean(tier && tier.candidates.length > 1);
  const priority = tier ? tier.priority : 0;
  const band = element('section', {
    className: `tier${parallel ? ' parallel' : ''}${tier ? '' : ' empty'}`,
    'data-render-key': `tier:${stage.group}:${priority}`,
    'data-priority-lane': priority,
    'data-lane-label': `P${index + 1}`,
    'aria-label': tier
      ? `${stage.group}, tier ${index + 1} of ${tierCount}${parallel ? ', parallel pool' : ''}`
      : `${stage.group}, no destinations`,
  });
  const shares = tier ? tierShares(tier) : new Map();
  const tones = tier ? toneMap(tier, shares) : new Map();
  const rail = element('div', { className: 'tier-rail' }, [
    element('span', { className: 'tier-tag', text: `P${index + 1}` }),
  ]);
  const head = element('header', { className: 'tier-head' }, [
    element('span', { className: 'tier-note', text: tierNote(tier, index, parallel) }),
    parallel ? splitBar(tier, shares, tones) : null,
    button('+', {
      className: 'tier-add',
      'data-insert-into': `${stage.group}:${priority}`,
      'aria-label': `Add a destination that runs in parallel with tier ${index + 1} of ${stage.group}`,
      title: 'Add a destination that runs in parallel with this tier',
      disabled: context.blocked,
    }),
  ]);
  const cards = element('div', { className: 'tier-cards' });
  for (const candidate of tier?.candidates || []) {
    cards.append(candidateCard(candidate, {
      ...context,
      tierSize: tier.candidates.length,
      tierIndex: index,
      tierCount,
      share: percent(shares.get(candidate.id)),
      tone: parallel ? tones.get(candidate.id) || 'muted' : '',
    }));
  }
  if (!tier) {
    cards.append(element('p', {
      className: 'empty-copy',
      text: 'Drop a destination here, or use the insert control to add one.',
    }));
  }
  band.append(rail, element('div', { className: 'tier-main' }, [head, cards]));
  return band;
}

export function stageTiers(stage, config, context) {
  const body = element('div', { className: 'stage-body' });
  const tiers = groupTiers(config, stage.group);
  tiers.forEach((tier, index) => {
    body.append(tierGap(stage.group, index, '+ tier here', context.blocked));
    body.append(tierBand(stage, tier, index, tiers.length, context));
  });
  if (!tiers.length) body.append(tierBand(stage, null, 0, 0, context));
  body.append(tierGap(
    stage.group,
    tiers.length,
    tiers.length ? '+ tier at the end' : '+ add the first destination',
    context.blocked,
  ));
  return body;
}
