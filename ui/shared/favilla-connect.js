import { iconSvg } from './icons.js';

let activeModal = null;

function closeModal() {
  if (activeModal) {
    activeModal.remove();
    activeModal = null;
  }
}

export async function openFavillaConnectModal() {
  closeModal();
  const overlay = document.createElement('div');
  overlay.className = 'modal-backdrop favilla-connect-modal';
  overlay.innerHTML = `
    <div class="fc-modal" role="dialog" aria-modal="true" aria-labelledby="fc-title">
      <div class="fc-head">
        <div>
          <h2 id="fc-title">Connect Favilla</h2>
          <p class="fc-sub">One-time link expires in 10 minutes.</p>
        </div>
        <button type="button" class="icon-button" data-close aria-label="Close">${iconSvg('x', 'icon')}</button>
      </div>
      <div class="fc-body" data-body>
        <p class="fc-sub">Creating one-time link...</p>
      </div>
    </div>`;
  overlay.addEventListener('click', (event) => {
    if (event.target === overlay || event.target.closest('[data-close]')) closeModal();
  });
  document.body.appendChild(overlay);
  activeModal = overlay;

  const body = overlay.querySelector('[data-body]');
  try {
    const response = await fetch('/admin/favilla/connect-link', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        label: 'Favilla',
        public_url: window.location.origin,
      }),
    });
    const data = await response.json().catch(() => ({}));
    if (!response.ok || !data.favilla_url) {
      throw new Error(data?.error?.message || 'Could not create link');
    }
    body.innerHTML = `
      <div class="fc-actions">
        <a class="button primary" href="${escapeAttr(data.favilla_url)}">Open in Favilla</a>
        <button type="button" class="button" data-copy>Copy Link</button>
      </div>
      <div class="fc-url-box">
        <code>${escapeHtml(data.web_url)}</code>
      </div>
      <p class="fc-sub" data-status>Single-use link. Safe to share until claimed.</p>`;
    const copyBtn = body.querySelector('[data-copy]');
    const status = body.querySelector('[data-status]');
    copyBtn?.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(data.web_url);
        copyBtn.textContent = 'Copied';
        if (status) status.textContent = 'Copied universal link to clipboard.';
      } catch {
        if (status) status.textContent = 'Select and copy the link above.';
      }
    });
  } catch (error) {
    body.innerHTML = `<p class="fc-error">${escapeHtml(String(error.message || error))}</p>`;
  }
}

function escapeHtml(value) {
  return String(value ?? '').replace(/[&<>"']/g, (ch) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[ch]));
}

function escapeAttr(value) {
  return escapeHtml(value);
}
