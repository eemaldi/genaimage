import { vi } from 'vitest';

export type Route = (init: RequestInit) => Response | Promise<Response>;

export const jsonResponse = (body: unknown | string, status = 200) =>
  new Response(typeof body === 'string' ? body : JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  });

export const problemResponseBody = (body: Record<string, unknown>) =>
  new Response(JSON.stringify(body), {
    status: body.status as number,
    headers: { 'Content-Type': 'application/problem+json' },
  });

/** A fake server for the real API client: tests see headers and exact body text. */
export function createFakeServer() {
  const routes = new Map<string, Route>();
  const calls: {
    method: string;
    url: string;
    headers: Headers;
    body?: string;
  }[] = [];
  const fetcher = vi.fn<typeof fetch>(async (input, init = {}) => {
    const url = String(input);
    const method = init.method ?? 'GET';
    calls.push({
      method,
      url,
      headers: new Headers(init.headers),
      body: typeof init.body === 'string' ? init.body : undefined,
    });
    const route =
      routes.get(`${method} ${url}`) ??
      routes.get(`${method} ${url.split('?')[0]}`);
    if (!route) throw new Error(`No fake route for ${method} ${url}`);
    return route(init);
  });
  return {
    fetcher,
    calls,
    on(method: string, url: string, route: Route | unknown | string) {
      routes.set(
        `${method} ${url}`,
        typeof route === 'function'
          ? (route as Route)
          : () => jsonResponse(route as object | string),
      );
    },
    callsTo: (method: string, url: string) =>
      calls.filter(
        (call) => call.method === method && call.url.split('?')[0] === url,
      ),
    reset() {
      routes.clear();
      calls.length = 0;
      fetcher.mockClear();
    },
  };
}
