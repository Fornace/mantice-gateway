import { button, byId, element, renderInto } from './dom.js';
import { currentConfig } from './store.js';

export function renderSetupStrip() {
  const strip = byId('setupStrip');
  if (!strip) return;
  const config = currentConfig();
  if (!config) {
    strip.hidden = true;
    return;
  }
  const hasProviders = (config.providers || []).length > 0;
  const hasGroups = (config.model_groups || []).length > 0;
  const hasDeployments = (config.deployments || []).length > 0;
  if (hasProviders && hasGroups && hasDeployments) {
    strip.hidden = true;
    return;
  }
  strip.hidden = false;
  const steps = [
    {
      n: '1',
      title: 'Connect a provider',
      desc: 'Add an API key or link an AI account.',
      done: hasProviders,
      action: hasProviders ? null : { label: 'Open Providers', href: '/providers' },
    },
    {
      n: '2',
      title: 'Create a route and destination',
      desc: 'Name your client route and attach an upstream model.',
      done: hasGroups && hasDeployments,
      action: hasGroups && hasDeployments
        ? null
        : { label: hasGroups ? 'Add destination' : 'New route', dataset: hasGroups ? 'setupAddDest' : 'setupAddRoute' },
    },
    {
      n: '3',
      title: 'Connect Favilla or an API client',
      desc: 'Pair your Mac client in one click or issue an API key.',
      done: false,
      action: { label: 'Connect Favilla', dataset: 'setupFavilla' },
    },
  ];
  renderInto(strip, container => {
    const head = element('div', { className: 'setup-head' }, [
      element('strong', { text: 'Finish setup' }),
      element('span', { text: 'Three steps to route live traffic through Mantice.' }),
    ]);
    const grid = element('div', { className: 'setup-steps' });
    for (const step of steps) {
      const card = element('div', { className: `setup-step${step.done ? ' is-done' : ''}` });
      card.append(
        element('span', { className: 'setup-num', text: step.done ? '✓' : step.n }),
        element('div', { className: 'setup-copy' }, [
          element('strong', { text: step.title }),
          element('span', { text: step.desc }),
        ]),
      );
      if (step.action) {
        if (step.action.href) {
          card.append(element('a', { className: 'button primary mini-btn', href: step.action.href, text: step.action.label }));
        } else {
          const btn = button(step.action.label, { className: 'button primary mini-btn' });
          btn.dataset[step.action.dataset] = '1';
          card.append(btn);
        }
      }
      grid.append(card);
    }
    container.append(head, grid);
  });
}
