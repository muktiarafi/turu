// Low-level HTTP and SSE transport helpers for Turu Monitor & Control.

import type { CommandReply } from "./types";

export class HttpError extends Error {
  readonly status: number;
  readonly body: CommandReply;

  constructor(message: string, status: number, body: CommandReply) {
    super(message);
    this.name = "HttpError";
    this.status = status;
    this.body = body;
  }
}

export const botPath = (id: string, route = ""): string =>
  `/api/bots/${encodeURIComponent(id)}${route}`;

/** When this page last started, stopped, or logged a bot in/out (`performance.now()`). */
export const commanded = new Map<string, number>();
const ENDS_SESSION = /^\/(script\/(load|start|stop)|login|logout|relogin|auto\/)/;

let keyProvider: () => string = () => "";
let unauthorizedHandler: () => void = () => {};

export function configureApi(
  getKey: () => string,
  onUnauthorized: () => void,
): void {
  keyProvider = getKey;
  unauthorizedHandler = onUnauthorized;
}

export function authHeaders(): Record<string, string> {
  const key = keyProvider();
  return key ? { Authorization: `Bearer ${key}` } : {};
}

/**
 * Reads Server-Sent Events from a `fetch` response (used instead of `EventSource` because
 * `EventSource` cannot send the `Authorization: Bearer` header).
 */
export async function readEvents(
  response: Response,
  eventName: string,
  onData: (data: string) => void,
): Promise<void> {
  if (!response.body) return;
  const reader = response.body
    .pipeThrough(new TextDecoderStream())
    .getReader();
  let buffer = "";
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return;
      buffer = (buffer + value).replace(/\r\n/g, "\n");
      let end: number;
      while ((end = buffer.indexOf("\n\n")) >= 0) {
        const lines = buffer.slice(0, end).split("\n");
        buffer = buffer.slice(end + 2);
        const data = lines
          .filter((line) => line.startsWith("data:"))
          .map((line) => line.slice(5).trimStart())
          .join("\n");
        if (data && lines.includes(`event: ${eventName}`)) {
          onData(data);
        }
      }
    }
  } finally {
    reader.releaseLock();
  }
}

/** Performs an authenticated GET returning parsed JSON, or throws `HttpError`. */
export async function getJson<T>(
  path: string,
  signal?: AbortSignal,
): Promise<T> {
  const response = await fetch(path, {
    headers: authHeaders(),
    cache: "no-store",
    signal,
  });
  const body = (await response.json().catch(() => ({}))) as CommandReply;
  if (response.status === 401) unauthorizedHandler();
  if (!response.ok) {
    throw new HttpError(
      body.error ?? `HTTP ${response.status}`,
      response.status,
      body,
    );
  }
  return body as T;
}

/** Sends a per-bot POST command, tracking self-initiated session changes for notification muting. */
export async function postBot(
  id: string,
  route: string,
  payload?: unknown,
): Promise<CommandReply> {
  const headers: Record<string, string> = authHeaders();
  const init: RequestInit = { method: "POST", headers };
  if (payload !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(payload);
  }
  const mark = () => {
    if (ENDS_SESSION.test(route) || /[?&]stop=1(&|$)/.test(route)) {
      commanded.set(id, performance.now());
    }
  };
  mark();
  const response = await fetch(botPath(id, route), init);
  const body = (await response.json().catch(() => ({}))) as CommandReply;
  mark();
  if (response.status === 401) unauthorizedHandler();
  if (!response.ok) {
    throw new HttpError(
      body.error ?? `HTTP ${response.status}`,
      response.status,
      body,
    );
  }
  return body;
}

/** Sends a host-level POST request (`/api/host/...`). */
export async function postHost(
  path: string,
  payload?: unknown,
): Promise<CommandReply> {
  const headers: Record<string, string> = authHeaders();
  const init: RequestInit = { method: "POST", headers };
  if (payload !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(payload);
  }
  const response = await fetch(path, init);
  const body = (await response.json().catch(() => ({}))) as CommandReply;
  if (response.status === 401) unauthorizedHandler();
  if (!response.ok) {
    throw new HttpError(
      body.error ?? `HTTP ${response.status}`,
      response.status,
      body,
    );
  }
  return body;
}
