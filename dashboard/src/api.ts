let cachedToken: string | null = null;

/**
 * Reads the per-launch session token injected into index.html by the local ATLAS server:
 * `<meta name="atlas-token" content="..." />`
 */
export function getAtlasToken(): string {
  if (cachedToken !== null) {
    return cachedToken;
  }
  if (typeof document !== 'undefined') {
    const meta = document.querySelector<HTMLMetaElement>('meta[name="atlas-token"]');
    cachedToken = meta?.content?.trim() ?? '';
  } else {
    cachedToken = '';
  }
  return cachedToken;
}

/**
 * Shared same-origin fetch helper for all `/api/*` requests.
 * Automatically attaches `X-Atlas-Token` from the injected `<meta name="atlas-token">` tag.
 */
export function apiFetch(input: string, init?: RequestInit): Promise<Response> {
  const headers = new Headers(init?.headers);
  const token = getAtlasToken();
  if (token) {
    headers.set('X-Atlas-Token', token);
  }
  return fetch(input, {
    ...init,
    credentials: 'same-origin',
    headers,
  });
}
