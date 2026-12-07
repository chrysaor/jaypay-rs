import { vi } from 'vitest'

export type ReceivedRequest = {
  url: string
  method: string
  contentType: string | null
  authorization: string | undefined
  body: string | null
}

export type Reply = { status?: number; body?: unknown; text?: string; headers?: Record<string, string> } | 'unreachable'

type Answer = Reply | Promise<Reply>

export function fakeServer(reply: Answer | ((request: ReceivedRequest) => Answer)) {
  const received: ReceivedRequest[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init: RequestInit) => {
      const headers = new Headers(init.headers)
      const request = {
        url,
        method: init.method ?? 'GET',
        contentType: headers.get('Content-Type'),
        authorization: headers.get('Authorization') ?? undefined,
        body: init.body instanceof URLSearchParams ? init.body.toString() : typeof init.body === 'string' ? init.body : null,
      }
      received.push(request)
      const answer = await (typeof reply === 'function' ? reply(request) : reply)
      if (answer === 'unreachable') throw new TypeError('Failed to fetch')
      const { status = 200, body, text } = answer
      return new Response(text ?? (body === undefined ? null : JSON.stringify(body)), { status, headers: answer.headers })
    }),
  )
  return received
}

export function fakeRoutes(routes: Partial<Record<string, Answer>>) {
  return fakeServer((request) => routes[`${request.method} ${request.url}`] ?? { status: 404 })
}

export function heldReply() {
  let release: (reply: Reply) => void = () => undefined
  const reply = new Promise<Reply>((resolve) => {
    release = resolve
  })
  return { reply, release }
}

export function unreachableServer() {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.reject(new TypeError('Failed to fetch'))),
  )
}

export function jsonBody(request: ReceivedRequest | undefined): unknown {
  return JSON.parse(request?.body ?? 'null')
}
