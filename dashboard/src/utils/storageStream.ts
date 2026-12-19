import { apiFetch, isAtlasAuthError } from '../api';
import { StorageDeltaEvent } from '../types';

export type StreamConnectionState = 'connecting' | 'live' | 'unavailable' | 'reconnecting';

export interface StorageSnapshotVersion {
  generation: number;
  revision: number;
}

export interface StorageStreamStatus extends Partial<StorageSnapshotVersion> {
  usn_active: boolean;
  stream?: string;
  timestamp?: string;
  reason?: string | null;
  reset?: boolean;
}

export interface StorageStreamCallbacks {
  onStateChange: (state: StreamConnectionState) => void;
  onStatus?: (status: StorageStreamStatus) => void;
  onRevision?: (snapshot: StorageSnapshotVersion) => void;
  onDelta: (delta: StorageDeltaEvent) => void;
}

/**
 * Parses raw SSE text chunks into `{ event, data }` frames.
 */
export function parseSseBuffer(buffer: string): {
  events: { event: string; data: string }[];
  rest: string;
} {
  const normalized = buffer.replace(/\r\n/g, '\n');
  const blocks = normalized.split('\n\n');
  const rest = blocks.pop() ?? '';
  const events: { event: string; data: string }[] = [];

  for (const block of blocks) {
    if (!block.trim()) continue;
    let eventName = 'message';
    const dataLines: string[] = [];
    for (const line of block.split('\n')) {
      if (line.startsWith(':')) continue;
      if (line.startsWith('event:')) {
        eventName = line.slice(6).trim();
      } else if (line.startsWith('data:')) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length > 0) {
      events.push({ event: eventName, data: dataLines.join('\n') });
    }
  }

  return { events, rest };
}

const MAX_SSE_BUFFER_CHARS = 512 * 1024;

/**
 * Consumes `/api/storage/stream` via `fetch()` + `ReadableStream` with `X-Atlas-Token`
 * in request headers (never in URL query parameters), with exponential backoff reconnect
 * and graceful fallback when USN is unavailable (#26).
 */
export function subscribeStorageStream(callbacks: StorageStreamCallbacks): () => void {
  let closed = false;
  let controller: AbortController | null = null;
  let activeReader: ReadableStreamDefaultReader<Uint8Array> | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let attempt = 0;

  const scheduleReconnect = () => {
    if (closed) return;
    attempt += 1;
    if (attempt > 5) {
      callbacks.onStateChange('unavailable');
      return;
    }
    callbacks.onStateChange('reconnecting');
    const delayMs = Math.min(15000, 1000 * Math.pow(2, attempt - 1));
    reconnectTimer = setTimeout(() => {
      void connect();
    }, delayMs);
  };

  const connect = async () => {
    if (closed) return;
    controller = new AbortController();
    callbacks.onStateChange(attempt === 0 ? 'connecting' : 'reconnecting');

    try {
      // Strictly uses apiFetch -> sends X-Atlas-Token header, zero tokens in URL
      const resp = await apiFetch('/api/storage/stream', {
        method: 'GET',
        headers: { Accept: 'text/event-stream' },
        signal: controller.signal,
      });

      if (!resp.ok || !resp.body) {
        if (resp.status === 401 || resp.status === 403 || resp.status === 404) {
          callbacks.onStateChange('unavailable');
          return;
        }
        scheduleReconnect();
        return;
      }

      const reader = resp.body.getReader();
      activeReader = reader;
      const decoder = new TextDecoder();
      let buffer = '';
      attempt = 0;

      try {
        while (!closed) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          if (buffer.length > MAX_SSE_BUFFER_CHARS) {
            buffer = '';
            break;
          }
          const { events, rest } = parseSseBuffer(buffer);
          buffer = rest;

          for (const ev of events) {
            try {
              const parsed = JSON.parse(ev.data);
              if (ev.event === 'status') {
                callbacks.onStatus?.(parsed);
                callbacks.onStateChange(parsed.usn_active ? 'live' : 'unavailable');
              }
              if ((ev.event === 'status' || ev.event === 'revision')
                && Number.isSafeInteger(parsed.generation) && Number.isSafeInteger(parsed.revision)) {
                callbacks.onRevision?.({ generation: parsed.generation, revision: parsed.revision });
              } else if (ev.event === 'delta') {
                callbacks.onDelta(parsed);
              }
            } catch {
              // ignore malformed JSON frame
            }
          }
        }
      } finally {
        if (activeReader === reader) {
          activeReader = null;
        }
        void reader.cancel().catch(() => {});
      }

      if (!closed) {
        scheduleReconnect();
      }
    } catch (err) {
      if (isAtlasAuthError(err)) {
        callbacks.onStateChange('unavailable');
        return;
      }
      if (!closed) {
        scheduleReconnect();
      }
    }
  };

  void connect();

  return () => {
    closed = true;
    if (reconnectTimer) clearTimeout(reconnectTimer);
    if (activeReader) {
      const r = activeReader;
      activeReader = null;
      void r.cancel().catch(() => {});
    }
    if (controller) controller.abort();
  };
}
