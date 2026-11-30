/* Shared styled confirmation dialog. Replaces native confirm() everywhere so
   destructive actions get the same readable, branded surface as the rest of
   the console. Returns a Promise<boolean>. */

let dialog = null;
let resolver = null;

function mount() {
  if (dialog) return dialog;
  dialog = document.createElement('dialog');
  dialog.className = 'confirm-dialog';
  dialog.innerHTML = `
    <form method="dialog">
      <h2 id="confirmTitle">Are you sure?</h2>
      <p id="confirmMessage"></p>
      <menu>
        <button type="button" class="secondary" data-confirm-cancel>Cancel</button>
        <button type="button" class="primary" data-confirm-ok>Confirm</button>
      </menu>
    </form>`;
  document.body.append(dialog);
  dialog.addEventListener('click', event => {
    const ok = event.target.closest('[data-confirm-ok]');
    const cancel = event.target.closest('[data-confirm-cancel]');
    if (!ok && !cancel && event.target !== dialog) return;
    settle(ok ? true : false);
  });
  dialog.addEventListener('cancel', () => settle(false));
  return dialog;
}

function settle(value) {
  if (!resolver) return;
  const resolve = resolver;
  resolver = null;
  dialog.close();
  resolve(value);
}

export function confirmAction(message, { title = 'Are you sure?', confirmLabel = 'Delete', danger = true } = {}) {
  const node = mount();
  node.querySelector('#confirmTitle').textContent = title;
  node.querySelector('#confirmMessage').textContent = message;
  const ok = node.querySelector('[data-confirm-ok]');
  ok.textContent = confirmLabel;
  ok.classList.toggle('danger', danger);
  resolver = null;
  node.showModal();
  ok.focus();
  return new Promise(resolve => { resolver = resolve; });
}
