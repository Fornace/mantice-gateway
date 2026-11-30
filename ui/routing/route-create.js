/* Route creation on the routing console. New route = a model group (starts
   disabled, then the destination dialog chains open so the operator finishes
   the route in one flow). New alias = a second client-facing name for an
   existing enabled group. Full editing lives on the groups page. */
import { byId, toast } from './dom.js';
import { state, rebuildRoutes, setSelectedRoute } from './store.js';
import { showDeploymentDialog } from './destinations.js';
import { publishDraft } from './publish.js';
import { openAliasForm, openGroupForm } from '../shared/route-forms.js';

async function createRoute() {
  if (!state.draft || state.recovering) return;
  const name = await openGroupForm({ getDraft: () => state.draft, save: publishDraft });
  if (!name) return;
  rebuildRoutes();
  setSelectedRoute(name);
  toast(`${name} created.`);
  showDeploymentDialog({ group: name });
}

async function createAliasRoute() {
  if (!state.draft || state.recovering) return;
  const name = await openAliasForm({ getDraft: () => state.draft, save: publishDraft });
  if (!name) return;
  rebuildRoutes();
  setSelectedRoute(name);
}

export function bindRouteCreate(signal) {
  byId('addRouteButton').addEventListener('click', () => void createRoute(), { signal });
  byId('addAliasButton').addEventListener('click', () => void createAliasRoute(), { signal });
}
