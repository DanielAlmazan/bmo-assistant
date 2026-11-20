// JSON helpers for BMO's HTTP API. Errors carry the server's message,
// which is already in Spanish.

/** An HTTP error with the server's text. */
export class ApiError extends Error {
  constructor(message: string, readonly status: number) {
    super(message);
  }
}

/** Sends a request and parses the JSON answer (or null for an empty one). */
export async function api<T = unknown>(method: string, url: string, body?: unknown): Promise<T> {
  const response = await fetch(url, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: 'no-store',
  });
  const text = await response.text();
  if (!response.ok) throw new ApiError(text.trim() || `Error ${response.status}`, response.status);
  return (text ? JSON.parse(text) : null) as T;
}

/** GET shorthand. */
export const get = <T = unknown>(url: string) => api<T>('GET', url);
