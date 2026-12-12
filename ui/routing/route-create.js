/* Full route and alias lifecycle right inside the Routes workbench:
   create route, edit/rename route, delete route with dependency preview,
   add alias (optionally pre-targeted to the selected route), retarget alias,
   and delete alias. */
import { byId, toast } from './dom.js';
import { state, selectedRoute, selectedGroup, rebuildRoutes, setSelectedRoute } from './store.js';
import { showDeploymentDialog } from './destinations.js';
import { publishDraft } from './publish.js';
import { openAliasForm, openGroupForm } from '../shared/route-forms.js';
import { confirmAction } from '../shared/confirm.js';
import { deleteAlias, deleteGroup, groupDependencies } from './mutations.js';

export async function createRoute() {
  if (!state.draft || state.recovering) return;
  const name = await openGroupForm({ getDraft: () => state.draft, save: publishDraft });
  if (!name) return;
  rebuildRoutes();
  setSelectedRoute(name);
  toast(`${name} created.`);
  showDeploymentDialog({ group: name });
}

export async function editCurrentRoute() {
  if (!state.draft || state.recovering) return;
  const route = selectedRoute();
  if (!route) return;
  if (route.kind === 'alias') {
    const ok = await openAliasForm({ getDraft: () => state.draft, alias: route.name, save: publishDraft });
    if (!ok) return;
    rebuildRoutes();
    setSelectedRoute(route.name);
    toast(`Alias ${route.name} updated.`);
    return;
  }
  const group = selectedGroup();
  if (!group) return;
  const nextName = await openGroupForm({ getDraft: () => state.draft, group, save: publishDraft });
  if (!nextName) return;
  rebuildRoutes();
  setSelectedRoute(nextName);
  toast(`${nextName} updated.`);
}

export async function deleteCurrentRoute() {
  if (!state.draft || state.recovering) return;
  const route = selectedRoute();
  if (!route) return;
  if (route.kind === 'alias') {
    return removeAlias(route.name);
  }
  const name = route.name;
  const deps = groupDependencies(state.draft, name);
  const parts = [];
  if (deps.deployments.length) parts.push(`${deps.deployments.length} destination${deps.deployments.length === 1 ? '' : 's'}`);
  if (deps.aliases.length) parts.push(`${deps.aliases.length} alias${deps.aliases.length === 1 ? '' : 'es'}`);
  const fallbackRefs = deps.fallbackSources.length + deps.fallbackParents.length;
  if (fallbackRefs) parts.push(`${fallbackRefs} fallback reference${fallbackRefs === 1 ? '' : 's'}`);
  const detail = parts.length
    ? `This also removes ${parts.join(', ')}.`
    : 'No destinations or aliases reference this route.';
  const confirmed = await confirmAction(detail, {
    title: `Delete ${name}?`,
    confirmLabel: 'Delete route',
    danger: true,
  });
  if (!confirmed) return;
  try {
    deleteGroup(state.draft, name, true);
    await publishDraft(`Deleted route ${name}.`);
    rebuildRoutes();
    const next = state.routes[0]?.name || null;
    if (next) setSelectedRoute(next);
    else {
      state.selected = null;
      document.dispatchEvent(new CustomEvent('mantice:render'));
    }
  } catch (error) {
    toast(`Could not delete ${name}: ${error.message}`);
  }
}

export async function createAliasRoute(defaultTarget = '') {
  if (!state.draft || state.recovering) return;
  const name = await openAliasForm({
    getDraft: () => state.draft,
    defaultTarget,
    save: publishDraft,
  });
  if (!name) return;
  rebuildRoutes();
  if (!defaultTarget) setSelectedRoute(name);
  else document.dispatchEvent(new CustomEvent('mantice:render'));
  toast(`Alias ${name} created.`);
}

export async function retargetAlias(aliasName) {
  if (!state.draft || state.recovering || !aliasName) return;
  const ok = await openAliasForm({
    getDraft: () => state.draft,
    alias: aliasName,
    save: publishDraft,
  });
  if (!ok) return;
  rebuildRoutes();
  document.dispatchEvent(new CustomEvent('mantice:render'));
  toast(`Alias ${aliasName} updated.`);
}

export async function removeAlias(aliasName) {
  if (!state.draft || state.recovering || !aliasName) return;
  const confirmed = await confirmAction(
    `Clients requesting ${aliasName} will stop resolving to ${state.draft.aliases?.[aliasName] || 'its target'}.`,
    {
      title: `Delete alias ${aliasName}?`,
      confirmLabel: 'Delete alias',
      danger: true,
    },
  );
  if (!confirmed) return;
  try {
    deleteAlias(state.draft, aliasName);
    await publishDraft(`Deleted alias ${aliasName}.`);
    rebuildRoutes();
    if (state.selected === aliasName) {
      const next = state.routes[0]?.name || null;
      if (next) setSelectedRoute(next);
      else state.selected = null;
    }
    document.dispatchEvent(new CustomEvent('mantice:render'));
  } catch (error) {
    toast(`Could not delete alias ${aliasName}: ${error.message}`);
  }
}

export function bindRouteCreate(signal) {
  byId('addRouteButton')?.addEventListener('click', () => void createRoute(), { signal });
  byId('addAliasButton')?.addEventListener('click', () => void createAliasRoute(), { signal });
  byId('editRouteButton')?.addEventListener('click', () => void editCurrentRoute(), { signal });
  byId('deleteRouteButton')?.addEventListener('click', () => void deleteCurrentRoute(), { signal });
}
