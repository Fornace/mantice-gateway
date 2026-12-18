/* Execution chain. Each candidate is a card that lays itself out by the width it
   gets (container query): alone in its tier it reads as one dense line, sharing a
   tier it becomes a compact stacked card beside its peers, so a parallel pool
   looks parallel. Drag/editor hooks stay on the data-attributes the pointer drag
   and click delegation already look for. */
import { button, element, formatCountdown, formatDuration } from './dom.js';
import { iconSvg } from '../shared/icons.js';
import {
  state, providerFor, deploymentHealth, circuitRemaining, resetCountdown, modelFacts,
  resetCreditsFor,
} from './store.js';
import { formatKpiLatency, formatSuccess } from './suggestions.js';
import { configuredEffort, thinkingOptions } from './reasoning.js';
import { fillModelSelect } from './model-catalog.js';
import { wrapFilterSelect } from '../shared/filter-select.js';

const QUARANTINE_FALLBACK = 'No upstream reason was recorded.';

function iconButton(label, action, value, description, disabled = false, tone = '') {
  const node = button('', {
    className: `row-action${tone ? ` ${tone}` : ''}`,
    [`data-${action}`]: value,
    'aria-label': description,
    title: description,
    disabled,
  });
  node.innerHTML = iconSvg(label);
  return node;
}

// Two different waits, never conflated: `resumes` is the provider's own reset
// deadline, `retry` is only when this gateway will probe again. An entitlement
// failure gets neither — nothing about it resumes.
export function healthClock(health) {
  if (!health.circuit) return null;
  const reset = resetCountdown(health.circuit);
  if (reset) {
    return {
      kind: 'resumes',
      text: `${reset.inexact ? '~' : ''}${formatCountdown(reset.seconds)}`,
      progress: reset.progress,
      title: `Provider resumes at ${new Date(reset.at * 1000).toLocaleString()}${
        reset.inexact ? ' — inferred, the provider gave no timezone' : ''}`,
    };
  }
  if (health.circuit.diagnosis?.kind === 'entitlement') return null;
  const remaining = circuitRemaining(health.circuit);
  if (remaining <= 0) return null;
  return {
    kind: 'retry',
    text: formatCountdown(remaining),
    progress: 0,
    title: 'Next probe of this route; the provider gave no reset time',
  };
}

export function healthLabel(health) {
  const clock = healthClock(health);
  if (!clock) return health.label;
  return `${health.label} · ${clock.kind} in ${clock.text}`;
}

function compactTokens(value) {
  if (!value) return 'unknown';
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(value % 1_000_000 ? 1 : 0)}M`;
  return `${Math.round(value / 1_000)}k`;
}

function reasoningLabel(facts) {
  if (facts.reasoningEnabled === false) return 'reasoning off';
  if (facts.reasoningEnabled === true) return `reasoning ${facts.reasoningEffort || 'on'}`;
  return facts.reasoningMode === 'unknown' ? 'reasoning unknown' : facts.reasoningMode;
}

function factChip(label, value, tone = '') {
  return element('span', { className: `fact-chip${tone ? ` ${tone}` : ''}` }, [
    element('span', { text: label }),
    element('strong', { text: value }),
  ]);
}

function deploymentFacts(facts, deployment) {
  const customKeys = Object.keys(deployment?.params || {}).filter(k => k !== 'reasoning_effort');
  const chips = [
    factChip('Price', `${facts.inputPrice}/${facts.outputPrice} per 1M`),
    factChip('Context', compactTokens(facts.context)),
    factChip('Output', compactTokens(facts.maxOutput)),
    factChip('Reasoning', reasoningLabel(facts).replace('reasoning ', '')),
    factChip('Requests', facts.requests ? facts.requests.toLocaleString() : 'No 24h data'),
  ];
  if (customKeys.length) {
    chips.push(factChip('Params', customKeys.join(', ')));
  }
  return element('div', { className: 'cand-facts', 'aria-label': 'Model details' }, chips);
}

/* Provider changes open an atomic provider/model confirmation dialog. */
function providerSelect(deployment, blocked) {
  const select = element('select', {
    className: 'provider-select',
    'data-provider': deployment.id,
    'aria-label': `Provider for ${deployment.id}`,
    title: 'Provider account serving this destination',
    disabled: blocked,
  });
  for (const provider of state.draft.providers) {
    select.append(element('option', { value: provider.id, text: provider.name || provider.id }));
  }
  select.value = deployment.provider_id;
  return wrapFilterSelect(select, {
    compact: true,
    mono: false,
    placeholder: 'Filter providers...',
    emptyText: 'No matching providers',
    className: 'provider-filter',
  });
}

/* Inline upstream-model editor backed by the provider's cached discovery
   inventory. Its adjacent refresh button updates only that provider. */
function modelCell(deployment, blocked) {
  const select = element('select', {
    className: 'model-select',
    'data-model': deployment.id,
    'aria-label': `Upstream model for ${deployment.id}`,
    title: `Models exposed by ${deployment.provider_id}`,
    autocomplete: 'off', disabled: blocked,
  });
  fillModelSelect(select, deployment.provider_id, deployment.upstream_model);
  return element('span', { className: 'cell model' }, [
    wrapFilterSelect(select, {
      compact: true,
      mono: true,
      placeholder: 'Filter models...',
      emptyText: 'No matching models',
    }),
    iconButton('rotate', 'refresh-model', deployment.id, `Refresh models from ${deployment.provider_id}`, blocked, 'refresh'),
  ]);
}

function thinkingCell(deployment, blocked) {
  const cardEntry = state.modelCards.get(deployment.id);
  const group = state.draft?.model_groups?.find(g => g.name === deployment.model_group);
  const mode = String(group?.mode || 'chat');
  const current = configuredEffort(deployment);
  const { supported, options } = thinkingOptions(cardEntry, null, {
    allowGeneric: mode === 'chat' || mode === 'hybrid',
    currentEffort: current,
  });
  if (!supported) {
    return element('span', {
      className: 'cell think none',
      text: '—',
      title: 'This model card reports no reasoning controls.',
    });
  }
  const select = element('select', {
    className: 'think-select',
    'data-think': deployment.id,
    'aria-label': `Thinking level for ${deployment.upstream_model}`,
    autocomplete: 'off', disabled: blocked,
  });
  for (const option of options) {
    select.append(element('option', { value: option.value, text: option.label }));
  }
  select.value = current;
  return element('span', { className: 'cell think' }, select);
}

/* Cross-stage moves without dragging: offered on the card you selected, because
   the stage you want is usually a scroll away from the row you are holding. */
function moveLine(deployment, stages, blocked) {
  if (stages.length < 2) return null;
  const select = element('select', {
    className: 'move-select',
    'data-move-group': deployment.id,
    'aria-label': `Move ${deployment.upstream_model} to another stage`,
    autocomplete: 'off', disabled: blocked,
  });
  select.append(element('option', { value: '', text: 'Move to another stage…' }));
  for (const stage of stages) {
    const label = stage.number === 1 ? `Primary · ${stage.group}` : `Fallback ${stage.fallbackNumber} · ${stage.group}`;
    select.append(element('option', {
      value: stage.group,
      text: label,
      disabled: stage.group === deployment.model_group,
    }));
  }
  select.value = '';
  return element('div', { className: 'cand-move' }, [
    element('label', { text: 'Move to' }),
    select,
  ]);
}

/* `state`, not `status`: shell.css owns a global `.status` pill that would wrap
   this cell in a border and padding it does not want. */
function metricCell(className, label, value, title = '') {
  return element('span', { className: `cell metric-cell ${className}`, title }, [
    element('span', { className: 'metric-label', text: label }),
    element('strong', { text: value }),
  ]);
}

function statusCell(deployment, health) {
  const isBadCred = health.circuit?.diagnosis?.kind === 'authentication' || health.circuit?.http_status === 401;
  const tone = isBadCred ? 'bad' : health.circuit ? 'warn' : health.tone === 'quiet' ? 'off' : 'ok';
  const clock = healthClock(health);
  const children = [
    element('span', { className: 'state-mark', 'aria-hidden': 'true' }),
    element('span', { className: 'state-label', text: health.label }),
  ];
  if (clock) {
    children.push(element('span', {
      className: `state-clock ${clock.kind}`,
      'data-clock': deployment.id,
      title: clock.title,
      text: clock.text,
    }));
    // Elapsed share of the stated wait: a bar that moves even when the largest
    // unit does not, so a multi-day wait still reads as progressing.
    children.push(element('span', { className: 'state-bar', 'aria-hidden': 'true' }, [
      element('i', { 'data-bar': deployment.id, style: `width:${(clock.progress * 100).toFixed(2)}%` }),
    ]));
  }
  if (health.circuit) {
    const actions = element('span', { className: 'state-actions' });
    actions.append(button('Check', {
      className: 'state-action-btn', 'data-check-route': deployment.id,
      title: 'Verify this model with the current credentials',
    }));
    if (isBadCred) {
      actions.append(button('Fix', {
        className: 'state-action-btn fix-btn',
        'data-fix-credential': deployment.provider_id,
        title: `Fix credential for ${deployment.provider_id}`,
      }));
    } else {
      const resetInfo = resetCreditsFor(deployment.provider_id);
      const hasReset = resetInfo && resetInfo.available_count > 0;
      actions.append(button('Reset', {
        className: 'state-action-btn reset-quota-btn',
        'data-reset-quota': deployment.id,
        title: hasReset ? 'Consume rate-limit reset credit' : 'Clear route circuit',
      }));
    }
    actions.append(button('i', {
      className: 'state-action-btn info-btn',
      'data-circuit-details': deployment.id,
      title: 'View full error details',
    }));
    actions.append(element('span', {
      className: 'circuit-reason',
      text: health.circuit.reason || QUARANTINE_FALLBACK,
      hidden: true,
    }));
    children.push(actions);
  }
  return element('span', {
    className: `cell state ${tone}`,
    'data-countdown': deployment.id,
    'aria-label': healthLabel(health),
  }, children);
}

function weightCell(deployment, context, blocked) {
  const { tierSize, tierIndex, share } = context;
  const title = tierSize > 1
    ? `Weight ${deployment.weight} of P${tierIndex + 1} · currently ${share} of this tier's traffic`
    : 'Weight only splits traffic when a tier holds more than one candidate';
  return element('span', { className: `cell weight${tierSize > 1 ? '' : ' lonely'}` }, [
    element('input', {
      type: 'number', min: '1', step: '1', value: deployment.weight,
      'data-weight': deployment.id, autocomplete: 'off',
      'aria-label': `Weight for ${deployment.upstream_model}`,
      title, disabled: blocked,
    }),
  ]);
}

export function candidateCard(deployment, context) {
  const { blocked, stages, tierSize, tierIndex, tierCount } = context;
  const health = deploymentHealth(deployment);
  const provider = providerFor(deployment);
  const resetInfo = resetCreditsFor(deployment.provider_id);
  const hasReset = resetInfo && resetInfo.available_count > 0;
  const exp = resetInfo?.expires_at ? new Date(resetInfo.expires_at).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }) : '';
  const creditBal = resetInfo?.credit_balance ? `${Math.round(Number(resetInfo.credit_balance)).toLocaleString()} credits` : '';
  const facts = modelFacts(
    deployment,
    state.modelCards.get(deployment.id),
    state.deploymentStats.get(deployment.id),
  );
  const selected = state.selectedDeployment === deployment.id;
  const isBadCred = health.circuit?.diagnosis?.kind === 'authentication' || health.circuit?.http_status === 401;
  const card = element('article', {
    className: [
      'cand',
      context.tone ? `tone-${context.tone}` : '',
      deployment.enabled ? '' : 'disabled',
      isBadCred ? 'quarantined-bad' : (health.circuit ? 'quarantined' : ''),
      selected ? 'selected' : '',
    ].filter(Boolean).join(' '),
    'data-deployment-card': deployment.id,
    'data-inspect-deployment': deployment.id,
    tabIndex: 0,
  });
  const body = element('div', { className: 'cand-body' });
  const providerName = provider?.name || deployment.provider_id;
  const head = element('div', { className: 'cand-head' }, [
    element('div', { className: 'cand-identity' }, [
      element('span', { className: `cand-blip ${health.tone}`, 'aria-hidden': 'true' }),
      element('span', { className: 'cell who', title: providerName }, [
        providerSelect(deployment, blocked),
      ]),
      modelCell(deployment, blocked),
      hasReset ? (() => {
        const pill = element('span', {
          className: 'reset-pill',
          title: `${resetInfo.available_count} reset credit${resetInfo.available_count > 1 ? 's' : ''} available, expires ${exp}`,
        });
        pill.innerHTML = `${iconSvg('repeat', 'pill-icon')}<span>${resetInfo.available_count} reset · exp ${exp}</span>`;
        return pill;
      })() : null,
      resetInfo?.has_credits ? (() => {
        const pill = element('span', {
          className: 'credit-pill',
          title: `Account credit balance: ${Number(resetInfo.credit_balance || 0).toLocaleString()} credits`,
        });
        pill.innerHTML = `${iconSvg('credits', 'pill-icon')}<span>${creditBal}</span>`;
        return pill;
      })() : null,
    ]),
    element('div', { className: 'cand-actions', role: 'group', 'aria-label': `Actions for ${deployment.upstream_model}` }, [
      iconButton('pencil', 'edit-deployment', deployment.id, `Edit ${deployment.id}`, blocked),
      isBadCred
        ? iconButton('key', 'fix-credential', deployment.provider_id, `Fix credential for ${providerName}`, blocked, 'action-fix danger')
        : iconButton('rotate', 'reset-quota', deployment.id, hasReset ? `Reset quota (${resetInfo.available_count} available, expires ${exp})` : `Reset quota for ${deployment.upstream_model}`, blocked, 'action-reset'),
      iconButton('arrowup', 'move-priority', `${deployment.id}:-1`, 'Move earlier in the running order', blocked || (tierSize === 1 && tierIndex === 0)),
      iconButton('arrowdown', 'move-priority', `${deployment.id}:1`, 'Move later in the running order', blocked || (tierSize === 1 && tierIndex === tierCount - 1)),
      iconButton(deployment.enabled ? 'power' : 'circle', 'toggle-deployment', deployment.id, deployment.enabled ? 'Disable destination' : 'Enable destination', blocked),
      iconButton('x', 'delete-deployment', deployment.id, `Delete ${deployment.upstream_model}`, blocked, 'danger'),
    ]),
  ]);
  const summary = element('div', { className: 'cand-summary' }, [
    statusCell(deployment, health),
    metricCell('success', 'Success', formatSuccess(facts.successRate), facts.requests
      ? `${facts.requests.toLocaleString()} requests in 24h` : 'No 24h data'),
    metricCell('latency', 'Avg latency', formatKpiLatency(facts.averageLatencyMs)),
    element('label', { className: 'field-cell reasoning-field' }, [
      element('span', { className: 'metric-label', text: 'Reasoning' }),
      thinkingCell(deployment, blocked),
    ]),
    element('label', { className: 'field-cell weight-field' }, [
      element('span', { className: 'metric-label', text: tierSize > 1 ? `Weight · ${context.share}` : 'Weight' }),
      weightCell(deployment, context, blocked),
    ]),
  ]);
  const content = element('div', { className: 'cand-content' }, [head, summary]);
  body.append(
    element('div', { className: 'cell handle' }, button('⠿', {
      className: 'grip',
      'data-drag-deployment': deployment.id,
      'aria-label': `Drag ${deployment.upstream_model} to another tier or stage`,
      title: blocked ? 'Waiting for server reconciliation' : 'Drag to another tier or stage. Use the arrow and Move to controls for precise placement.',
      disabled: blocked,
    })),
    content,
  );
  if (selected) content.append(deploymentFacts(facts, deployment));
  const move = moveLine(deployment, stages, blocked);
  if (move) content.append(move);
  card.append(body);
  return card;
}
