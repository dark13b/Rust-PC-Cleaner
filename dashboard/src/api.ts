import { useCallback, useEffect, useRef, useState } from 'react';
import type { AtlasBundle, AtlasSettings, DatasetName } from './types';

let cachedToken: string | null = null;
let bootstrapPromise: Promise<string> | null = null;
let sessionRefreshPromise: Promise<string> | null = null;

export class AtlasAuthError extends Error {
  readonly status = 401;
  constructor(message = 'HTTP 401') {
    super(message);
    this.name = 'AtlasAuthError';
  }
}

export function isAtlasAuthError(err: unknown): boolean {
  return (
    err instanceof AtlasAuthError ||
    (err instanceof Error && (err.name === 'AtlasAuthError' || /\b401\b/.test(err.message)))
  );
}

/**
 * Extracts and immediately scrubs `#atlas-bootstrap=<nonce>` (or `#<route>&atlas-bootstrap=<nonce>`)
 * from `window.location.hash` via `history.replaceState` so the single-use nonce never lingers
 * in browser history or the address bar (API-01).
 */
function consumeBootstrapNonceFromHash(): string | null {
  if (typeof window === 'undefined' || !window.location?.hash) {
    return null;
  }
  const rawHash = window.location.hash.replace(/^#/, '');
  if (!rawHash) return null;
  const parts = rawHash.split('&');
  let nonce: string | null = null;
  const remaining: string[] = [];
  for (const part of parts) {
    const eq = part.indexOf('=');
    const key = eq >= 0 ? part.slice(0, eq) : part;
    if (key === 'atlas-bootstrap' && eq >= 0) {
      const val = decodeURIComponent(part.slice(eq + 1)).trim();
      if (val) nonce = val;
    } else if (part) {
      remaining.push(part);
    }
  }
  if (!nonce) return null;
  try {
    const cleanHash = remaining.length > 0 ? `#${remaining.join('&')}` : '';
    const nextUrl = `${window.location.pathname}${window.location.search}${cleanHash}`;
    window.history.replaceState(null, '', nextUrl);
  } catch {
    // ignore history API errors in restricted environments
  }
  return nonce;
}

/**
 * Resets cached auth state (used by unit tests).
 */
export function resetAtlasAuthForTest(): void {
  cachedToken = null;
  bootstrapPromise = null;
  sessionRefreshPromise = null;
}

/**
 * Reads the per-launch session token from memory or `<meta name="atlas-token">`.
 */
export function getAtlasToken(): string {
  if (cachedToken !== null) {
    return cachedToken;
  }
  if (typeof document !== 'undefined') {
    const meta = document.querySelector<HTMLMetaElement>('meta[name="atlas-token"]');
    const content = meta?.content?.trim() ?? '';
    if (content) {
      cachedToken = content;
      return cachedToken;
    }
  }
  return '';
}

/**
 * Exchanges a single-use `#atlas-bootstrap=<nonce>` fragment via `POST /api/auth/bootstrap`
 * (setting the `HttpOnly; SameSite=Strict` `atlas_session` cookie and caching the token in memory).
 */
export async function ensureAtlasBootstrap(): Promise<string> {
  const nonce = consumeBootstrapNonceFromHash();
  if (cachedToken) return cachedToken;

  if (nonce) {
    if (!bootstrapPromise) {
      bootstrapPromise = (async () => {
        try {
          const res = await fetch('/api/auth/bootstrap', {
            method: 'POST',
            credentials: 'same-origin',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ nonce }),
          });
          if (res.ok) {
            const data = await res.json();
            if (data && typeof data.token === 'string' && data.token.trim()) {
              const tok = data.token.trim();
              cachedToken = tok;
              return tok;
            }
          }
        } catch {
          // fall through to meta/session fallback
        } finally {
          bootstrapPromise = null;
        }
        return getAtlasToken();
      })();
    }
    return bootstrapPromise;
  }

  if (bootstrapPromise) {
    return bootstrapPromise;
  }

  return getAtlasToken();
}

function hasPendingBootstrap(): boolean {
  if (bootstrapPromise) return true;
  if (typeof window !== 'undefined' && window.location?.hash?.includes('atlas-bootstrap=')) {
    return true;
  }
  return false;
}

/**
 * Recovers the in-memory session token from an existing `HttpOnly` `atlas_session` cookie
 * via `POST /api/auth/session` (used when `index.html` was cached without `<meta>` token).
 */
async function refreshTokenFromSessionCookie(): Promise<string> {
  if (!sessionRefreshPromise) {
    sessionRefreshPromise = (async () => {
      try {
        const res = await fetch('/api/auth/session', {
          method: 'POST',
          credentials: 'same-origin',
        });
        if (res.ok) {
          const data = await res.json();
          if (data && typeof data.token === 'string' && data.token.trim()) {
            const tok = data.token.trim();
            cachedToken = tok;
            return tok;
          }
        }
      } catch {
        // ignore network errors
      } finally {
        sessionRefreshPromise = null;
      }
      return '';
    })();
  }
  return sessionRefreshPromise;
}

/**
 * Shared same-origin fetch helper for all `/api/*` requests.
 * Awaits `#atlas-bootstrap` exchange if present, attaches `X-Atlas-Token`,
 * and automatically recovers via `POST /api/auth/session` on a 401 if a valid
 * `HttpOnly` `atlas_session` cookie is present (API-01).
 */
export function apiFetch(input: string, init?: RequestInit): Promise<Response> {
  const buildHeaders = (tok: string) => {
    const headers = new Headers(init?.headers);
    if (tok) {
      headers.set('X-Atlas-Token', tok);
    }
    return headers;
  };

  const executeWithToken = (tok: string): Promise<Response> => {
    const firstPromise = fetch(input, {
      ...init,
      credentials: 'same-origin',
      headers: buildHeaders(tok),
    });
    if (input.startsWith('/api/') && !input.startsWith('/api/auth/')) {
      return firstPromise.then(async (res) => {
        if (res && res.status === 401) {
          if (cachedToken === tok || (!tok && cachedToken === null)) {
            cachedToken = null;
          }
          const recovered =
            cachedToken && cachedToken !== tok
              ? cachedToken
              : await refreshTokenFromSessionCookie();
          if (recovered) {
            const retryRes = await fetch(input, {
              ...init,
              credentials: 'same-origin',
              headers: buildHeaders(recovered),
            });
            if (retryRes && retryRes.status === 401) {
              if (cachedToken === recovered) {
                cachedToken = null;
              }
              throw new AtlasAuthError('HTTP 401');
            }
            return retryRes;
          }
          throw new AtlasAuthError('HTTP 401');
        }
        return res;
      });
    }
    return firstPromise;
  };

  if (hasPendingBootstrap()) {
    return ensureAtlasBootstrap().then((tok) => executeWithToken(tok));
  }

  return executeWithToken(getAtlasToken());
}

export interface DangerPlanResponse {
  plan_id: string;
  expires_in_seconds: number;
  challenge_code: string;
  executable_count: number;
  blocked_protected_count: number;
  items: any[];
}

export async function planDangerDelete(paths: string[], reason?: string): Promise<DangerPlanResponse> {
  const res = await apiFetch('/api/danger/plan', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ paths, reason }),
  });
  const data = await res.json();
  if (!res.ok || data.error) {
    throw new Error(data.error || `HTTP ${res.status}`);
  }
  return data as DangerPlanResponse;
}

export async function executeDangerDelete(params: {
  plan_id: string;
  item_ids: string[];
  challenge_code: string;
  reason?: string;
}): Promise<any> {
  const res = await apiFetch('/api/danger/delete', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      confirmed: true,
      plan_id: params.plan_id,
      item_ids: params.item_ids,
      challenge_code: params.challenge_code,
      reason: params.reason,
    }),
  });
  const data = await res.json();
  if (!res.ok || data.error) {
    throw new Error(data.error || `HTTP ${res.status}`);
  }
  return data;
}

export interface DatasetQueryParams {
  offset?: number;
  limit?: number;
  q?: string;
  sort?: string;
  min_mb?: number;
  ext?: string;
  section?: string;
}

export interface OverviewResponse {
  summary?: any;
  storage_summary?: any;
  duplicates_summary?: any;
  cleanup_summary?: any;
  hardware_summary?: any;
  os_summary?: any;
  security_summary?: any;
  performance_summary?: any;
  settings?: Partial<AtlasSettings>;
  scan_state?: any;
}

export interface IndexChildEntry {
  name: string;
  path: string;
  bytes: number;
  gb: number;
  files: number;
  is_dir: boolean;
  has_children: boolean;
  children?: IndexChildEntry[];
}

export interface IndexChildrenResponse {
  path: string;
  source?: string;
  total?: number;
  truncated?: boolean;
  children: IndexChildEntry[];
}

export interface UseDatasetResult<T> {
  data: T | null;
  loading: boolean;
  error: string | null;
  refetch: () => void;
}

// Module-level dataset cache + revision broadcast for invalidation on rescan/recycle/undo
const datasetCache = new Map<string, any>();
const cacheListeners = new Set<() => void>();

export function buildDatasetUrl(name: string, params?: DatasetQueryParams): string {
  const base = `/api/data/${encodeURIComponent(name)}`;
  if (!params) return base;
  const search = new URLSearchParams();
  if (params.offset !== undefined) search.set('offset', String(params.offset));
  if (params.limit !== undefined) search.set('limit', String(params.limit));
  if (params.q !== undefined && params.q !== '') search.set('q', params.q);
  if (params.sort !== undefined && params.sort !== '') search.set('sort', params.sort);
  if (params.min_mb !== undefined) search.set('min_mb', String(params.min_mb));
  if (params.ext !== undefined && params.ext !== '') search.set('ext', params.ext);
  if (params.section !== undefined && params.section !== '') search.set('section', params.section);
  const qs = search.toString();
  return qs ? `${base}?${qs}` : base;
}

export function invalidateDatasetCache(name?: string): void {
  if (!name) {
    datasetCache.clear();
  } else {
    const prefix = `/api/data/${encodeURIComponent(name)}`;
    for (const key of Array.from(datasetCache.keys())) {
      if (key === prefix || key.startsWith(`${prefix}?`)) {
        datasetCache.delete(key);
      }
    }
  }
  cacheListeners.forEach((listener) => listener());
}

/**
 * Fetches the compact (<15 KB) first-paint overview from `GET /api/overview`.
 * Returns `null` if the endpoint is unavailable or does not return a valid overview payload
 * (allowing callers to gracefully fall back to `/api/bundle`).
 */
export async function fetchOverview(signal?: AbortSignal): Promise<OverviewResponse | null> {
  try {
    const res = await apiFetch('/api/overview', { signal });
    if (res.status === 401) {
      throw new AtlasAuthError('HTTP 401');
    }
    if (!res.ok) return null;
    const data = await res.json();
    if (!data || typeof data !== 'object' || Array.isArray(data)) return null;
    const hasOverviewKey =
      'summary' in data ||
      'storage_summary' in data ||
      'duplicates_summary' in data ||
      'cleanup_summary' in data;
    if (!hasOverviewKey) return null;
    return data as OverviewResponse;
  } catch (err) {
    if (isAtlasAuthError(err)) throw err;
    return null;
  }
}

export async function cancelActiveScan(): Promise<{ ok: boolean; error?: string }> {
  try {
    const res = await apiFetch('/api/scan/cancel', { method: 'POST' });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      return { ok: false, error: (data && typeof data.error === 'string' && data.error) || `HTTP ${res.status}` };
    }
    return { ok: true };
  } catch (err: any) {
    return { ok: false, error: err?.message || 'Network error' };
  }
}

/**
 * Fetches a single dataset slice from `GET /api/data/{name}` with optional query params
 * (`offset`, `limit`, `q`, `sort`, `min_mb`, `ext`, `section`).
 */
export async function fetchDataset<T = any>(
  name: DatasetName | string,
  params?: DatasetQueryParams,
  options?: { signal?: AbortSignal; bypassCache?: boolean }
): Promise<T | null> {
  const url = buildDatasetUrl(name, params);
  if (!options?.bypassCache && datasetCache.has(url)) {
    return datasetCache.get(url) as T;
  }
  const res = await apiFetch(url, { signal: options?.signal });
  if (res.status === 401) {
    throw new AtlasAuthError('HTTP 401');
  }
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}`);
  }
  const data = (await res.json()) as T;
  datasetCache.set(url, data);
  return data;
}

function normalizeIndexChild(raw: any): IndexChildEntry | null {
  if (!raw || typeof raw !== 'object') return null;
  const path = String(raw.path ?? raw.full_path ?? '');
  if (!path) return null;
  const rawName = raw.name ?? path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  const bytes = Number(raw.bytes ?? raw.size_bytes ?? Math.round((Number(raw.gb ?? raw.size_gb ?? 0)) * 1_073_741_824));
  const gb =
    raw.gb !== undefined
      ? Number(raw.gb)
      : raw.size_gb !== undefined
      ? Number(raw.size_gb)
      : Number((bytes / 1_073_741_824).toFixed(4));
  const files = Number(raw.files ?? raw.file_count ?? 0);
  const isDir = Boolean(raw.is_dir ?? raw.is_directory ?? raw.kind === 'dir' ?? (Array.isArray(raw.children) && raw.children.length > 0));
  const hasChildren = Boolean(raw.has_children ?? (isDir && (raw.child_count === undefined || Number(raw.child_count) > 0)));
  return {
    name: String(rawName),
    path,
    bytes: Number.isFinite(bytes) ? bytes : 0,
    gb: Number.isFinite(gb) ? gb : 0,
    files: Number.isFinite(files) ? files : 0,
    is_dir: isDir,
    has_children: hasChildren,
    children: Array.isArray(raw.children)
      ? raw.children.map(normalizeIndexChild).filter((c: IndexChildEntry | null): c is IndexChildEntry => c !== null)
      : undefined,
  };
}

/**
 * Deep folder drilldown backed by `GET /api/index/children?path=...&limit=100`.
 * Returns `null` if unavailable so callers can gracefully fall back to in-memory `storage` tree or `/api/inspect`.
 */
export async function fetchIndexChildren(
  path: string,
  limit = 100,
  signal?: AbortSignal
): Promise<IndexChildrenResponse | null> {
  if (!path) return null;
  try {
    const qs = new URLSearchParams({ path, limit: String(limit) });
    const res = await apiFetch(`/api/index/children?${qs.toString()}`, { signal });
    if (!res.ok) return null;
    const data = await res.json();
    if (!data) return null;
    const rawList = Array.isArray(data)
      ? data
      : Array.isArray(data.children)
      ? data.children
      : Array.isArray(data.items)
      ? data.items
      : Array.isArray(data.entries)
      ? data.entries
      : null;
    if (!rawList) return null;
    const children = rawList
      .map(normalizeIndexChild)
      .filter((c: IndexChildEntry | null): c is IndexChildEntry => c !== null);
    return {
      path: String((!Array.isArray(data) && data.path) || path),
      source: !Array.isArray(data) ? data.source : undefined,
      total: !Array.isArray(data) && typeof data.total === 'number' ? data.total : children.length,
      truncated: !Array.isArray(data) ? Boolean(data.truncated) : false,
      children,
    };
  } catch {
    return null;
  }
}

/**
 * React hook for lazily fetching and caching an individual ATLAS dataset via `GET /api/data/{name}`.
 * Automatically re-fetches when `invalidateDatasetCache()` is called (e.g. after rescan, recycle, or undo).
 */
export function useDataset<T = any>(
  name: DatasetName | string,
  params?: DatasetQueryParams,
  enabled = true
): UseDatasetResult<T> {
  const url = buildDatasetUrl(name, params);
  const [data, setData] = useState<T | null>(() => (enabled && datasetCache.has(url) ? (datasetCache.get(url) as T) : null));
  const [loading, setLoading] = useState<boolean>(() => enabled && !datasetCache.has(url));
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const bypassNextRef = useRef(false);

  useEffect(() => {
    const onInvalidate = () => {
      setRevision((r) => r + 1);
    };
    cacheListeners.add(onInvalidate);
    return () => {
      cacheListeners.delete(onInvalidate);
    };
  }, []);

  const refetch = useCallback(() => {
    bypassNextRef.current = true;
    setRevision((r) => r + 1);
  }, []);

  useEffect(() => {
    if (!enabled) {
      setLoading(false);
      return;
    }

    const bypass = bypassNextRef.current;
    bypassNextRef.current = false;

    if (!bypass && datasetCache.has(url)) {
      setData(datasetCache.get(url) as T);
      setLoading(false);
      setError(null);
      return;
    }

    const controller = new AbortController();
    setLoading(true);
    setError(null);

    fetchDataset<T>(name, params, { signal: controller.signal, bypassCache: bypass })
      .then((result) => {
        if (!controller.signal.aborted) {
          setData(result);
          setLoading(false);
        }
      })
      .catch((err: any) => {
        if (!controller.signal.aborted && err?.name !== 'AbortError') {
          setError(err?.message || 'Failed to load dataset');
          setLoading(false);
        }
      });

    return () => {
      controller.abort();
    };
  }, [url, enabled, revision]);

  return { data, loading, error, refetch };
}

export function createEmptyBundle(): AtlasBundle {
  return {
    summary: {},
    system_inventory: {},
    hardware_health: {},
    performance: {},
    storage: {},
    duplicates: {},
    forgotten_files: {},
    projects: {},
    unnecessary_files: {},
    git_repos: {},
    worktrees: {},
    ai_workspaces: {},
    dev_dependencies: {},
    applications: {},
    os_health: {},
    security: {},
    classification: {},
    cleanup_plan: {},
    tools_registry: {},
    audit_history: {},
  };
}

/**
 * Hydrates an `AtlasBundle` from the compact `GET /api/overview` payload for instant first paint,
 * preserving any already-fetched full datasets if `prev` is supplied.
 */
export function mergeOverviewIntoBundle(overview: OverviewResponse, prev?: AtlasBundle | null): AtlasBundle {
  const base = prev ? { ...prev } : createEmptyBundle();
  const ss = overview.storage_summary || {};
  const ds = overview.duplicates_summary || {};
  const cs = overview.cleanup_summary || {};

  const wastedGb =
    ds.total_recoverable_gb !== undefined
      ? ds.total_recoverable_gb
      : ds.total_wasted_bytes !== undefined
      ? Number((Number(ds.total_wasted_bytes) / 1_073_741_824).toFixed(2))
      : undefined;

  base.summary = overview.summary ?? base.summary ?? {};
  base.storage = {
    ...(base.storage || {}),
    ...(ss.generated_at ? { generated_at: ss.generated_at } : {}),
    ...(Array.isArray(ss.drives) ? { drives: ss.drives } : {}),
    summary: {
      ...(base.storage?.summary || {}),
      ...(ss.summary && typeof ss.summary === 'object' ? ss.summary : ss),
    },
  };
  base.duplicates = {
    ...(base.duplicates || {}),
    summary: {
      ...(base.duplicates?.summary || {}),
      ...(ds.summary && typeof ds.summary === 'object' ? ds.summary : ds),
      ...(ds.group_count !== undefined && ds.verified_groups_count === undefined
        ? { verified_groups_count: ds.group_count }
        : {}),
      ...(wastedGb !== undefined ? { total_recoverable_gb: wastedGb } : {}),
    },
  };
  if (overview.cleanup_summary) {
    base.cleanup_plan = {
      ...(base.cleanup_plan || {}),
      totals: {
        ...(base.cleanup_plan?.totals || {}),
        ...(cs.totals && typeof cs.totals === 'object' ? cs.totals : cs),
      },
    };
  }
  if (overview.hardware_summary) {
    base.hardware_health = { ...(base.hardware_health || {}), ...overview.hardware_summary };
  }
  if (overview.os_summary) {
    base.os_health = { ...(base.os_health || {}), ...overview.os_summary };
  }
  if (overview.security_summary) {
    base.security = { ...(base.security || {}), ...overview.security_summary };
  }
  if (overview.performance_summary) {
    base.performance = { ...(base.performance || {}), ...overview.performance_summary };
  }
  return base;
}
