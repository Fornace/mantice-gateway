export async function revokeSession(fetchImpl = fetch) {
  const response = await fetchImpl('/session/logout', {
    method: 'POST',
    credentials: 'same-origin',
  });
  if (response.ok) return;
  const contentType = response.headers.get('content-type') || '';
  const body = contentType.includes('application/json')
    ? await response.json() : await response.text();
  const message = body?.error?.message || body?.message || `${response.status} ${response.statusText}`;
  throw new Error(`Logout failed: ${message}`);
}

export async function revokeSessionAndRedirect(fetchImpl, redirect) {
  await revokeSession(fetchImpl);
  redirect('/login?next=%2F');
}
