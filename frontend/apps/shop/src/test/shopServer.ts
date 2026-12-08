import { vi } from 'vitest'

export type Received = { route: string; body: unknown }

export type Reply = { status?: number; body?: unknown } | 'unreachable'

export function shopServer(routes: Partial<Record<string, Reply | (() => Reply)>>) {
  const received: Received[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn((url: string, init: RequestInit) => {
      const route = `${init.method ?? 'GET'} ${url}`
      received.push({ route, body: typeof init.body === 'string' ? (JSON.parse(init.body) as unknown) : null })
      const found = routes[route] ?? { status: 404 }
      const reply = typeof found === 'function' ? found() : found
      if (reply === 'unreachable') return Promise.reject(new TypeError('Failed to fetch'))
      return Promise.resolve(new Response(reply.body === undefined ? null : JSON.stringify(reply.body), { status: reply.status ?? 200 }))
    }),
  )
  return received
}
