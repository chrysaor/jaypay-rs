import { randomBytes } from 'node:crypto'
import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'

export type Received = { method: string; path: string; authorization: string | undefined; body: unknown }

type Stored = {
  sessionId: string
  merchantId: string
  orderId: string
  orderName: string
  amount: number
  returnUrl: string
  status: 'OPEN' | 'PAID' | 'FAILED' | 'EXPIRED'
  paymentId: number | null
  paymentStatus: string | null
  createdAt: string
  expiresAt: string
}

type Answer = { status: number; body: string }

export function generatedCredential() {
  return `generated-${randomBytes(24).toString('hex')}`
}

function problem(status: number, error: string, message: string): Answer {
  return { status, body: JSON.stringify({ error, message }) }
}

export async function fakeJayPay(credential: string) {
  const sessions = new Map<string, Stored>()
  const received: Received[] = []
  let fixed: Answer | null = null

  function answerTo(request: Received): Answer {
    if (fixed) return fixed
    if (request.authorization !== `Bearer ${credential}`) {
      return problem(401, 'INVALID_API_KEY', 'Send an API key of the merchant that is not revoked as Authorization: Bearer <key>.')
    }
    if (request.method === 'POST' && request.path === '/checkout/sessions') {
      const order = request.body as Pick<Stored, 'orderId' | 'orderName' | 'amount' | 'returnUrl'>
      const existing = [...sessions.values()].find((session) => session.orderId === order.orderId)
      if (existing && existing.amount !== order.amount) {
        return problem(409, 'ORDER_ID_REUSED', 'This orderId already has a checkout session with another amount.')
      }
      const session = existing ?? {
        sessionId: `cs_${randomBytes(16).toString('hex')}`,
        merchantId: '7',
        orderId: order.orderId,
        orderName: order.orderName,
        amount: order.amount,
        returnUrl: order.returnUrl,
        status: 'OPEN' as const,
        paymentId: null,
        paymentStatus: null,
        createdAt: '2026-12-06T01:00:00Z',
        expiresAt: '2026-12-06T01:15:00Z',
      }
      sessions.set(session.sessionId, session)
      return { status: 200, body: JSON.stringify(session) }
    }
    const session = sessions.get(request.path.replace('/checkout/sessions/', ''))
    if (request.method === 'GET' && session) return { status: 200, body: JSON.stringify(session) }
    return problem(404, 'SESSION_NOT_FOUND', 'No checkout session has this id.')
  }

  const server = createServer((request, response) => {
    const chunks: Buffer[] = []
    request.on('data', (chunk: Buffer) => chunks.push(chunk))
    request.on('end', () => {
      const text = Buffer.concat(chunks).toString()
      const seen = {
        method: request.method ?? '',
        path: request.url ?? '',
        authorization: request.headers.authorization,
        body: text === '' ? null : (JSON.parse(text) as unknown),
      }
      received.push(seen)
      const answer = answerTo(seen)
      response.writeHead(answer.status, { 'Content-Type': 'application/json' }).end(answer.body)
    })
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const { port } = server.address() as AddressInfo

  return {
    apiUrl: `http://127.0.0.1:${String(port)}`,
    received,
    change(sessionId: string, change: Partial<Stored>) {
      const session = sessions.get(sessionId)
      if (!session) throw new Error(`the fake JayPay holds no session ${sessionId}`)
      sessions.set(sessionId, { ...session, ...change })
    },
    answers(status: number, body: string) {
      fixed = { status, body }
    },
    close: () =>
      new Promise<void>((resolve) => {
        server.close(() => {
          resolve()
        })
        server.closeAllConnections()
      }),
  }
}

export type FakeJayPay = Awaited<ReturnType<typeof fakeJayPay>>
