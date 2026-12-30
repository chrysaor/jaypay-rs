import { z } from 'zod'

export type Service =
  | 'auth'
  | 'membership'
  | 'banking'
  | 'money'
  | 'remittance'
  | 'payment'
  | 'money-aggregation'
  | 'money-query'
  | 'event-flow'
  | 'wallet'

type Credentials = { token: string; refresh: () => Promise<string | null>; end: () => void }

let credentials: Credentials | null = null

export function authorize(next: Credentials | null) {
  credentials = next
}

const problemSchema = z.object({
  error: z.string(),
  message: z.string(),
  violations: z.array(z.object({ rule: z.string(), message: z.string() })).optional(),
  answeredError: z.string().optional(),
  answeredMessage: z.string().optional(),
})

function readJson(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

function readProblem(text: string) {
  const parsed = problemSchema.safeParse(readJson(text))
  return parsed.success ? parsed.data : null
}

export class ServerError extends Error {
  readonly status: number
  readonly code: string | null
  readonly violations: string[]
  readonly answered: { error: string; message: string } | null
  readonly body: unknown

  constructor(status: number, text: string) {
    const problem = readProblem(text)
    super(problem?.message ?? `The server returned an error (HTTP ${String(status)}). ${text}`.trim())
    this.status = status
    this.body = readJson(text)
    this.code = problem?.error ?? null
    this.violations = problem?.violations?.map((violation) => violation.message) ?? []
    this.answered =
      problem?.answeredError === undefined
        ? null
        : { error: problem.answeredError, message: problem.answeredMessage ?? '' }
  }
}

export class OutcomeUnknown extends Error {
  constructor() {
    super(
      'No answer arrived, so it is not known whether the server did it. Check the result before you try again.',
    )
  }
}

const reads = new WeakSet<RequestInit>()

function changes(init: RequestInit) {
  return (init.method ?? 'GET') !== 'GET' && !reads.has(init)
}

function withToken(init: RequestInit, token: string): RequestInit {
  const headers = new Headers(init.headers)
  headers.set('Authorization', `Bearer ${token}`)
  return { ...init, headers }
}

export function postJson(value: unknown): RequestInit {
  return { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(value) }
}

export function queryJson(value: unknown): RequestInit {
  const init = postJson(value)
  reads.add(init)
  return init
}

async function send(service: Service, path: string, init: RequestInit, token: string | undefined) {
  try {
    return await fetch(`/api/${service}${path}`, token ? withToken(init, token) : init)
  } catch {
    if (changes(init)) throw new OutcomeUnknown()
    throw new Error('Could not reach the server.')
  }
}

async function bodyOf(response: Response, init: RequestInit) {
  try {
    return await response.text()
  } catch {
    if (changes(init)) throw new OutcomeUnknown()
    throw new Error('The answer of the server broke off.')
  }
}

async function answered(service: Service, path: string, init: RequestInit): Promise<Response> {
  const sent = credentials
  let response = await send(service, path, init, sent?.token)
  if (response.status === 401 && sent) {
    const token = await sent.refresh()
    if (token !== null) {
      response = await send(service, path, init, token)
      if (response.status === 401) sent.end()
    }
  }
  if (!response.ok) {
    const text = await bodyOf(response, init)
    if (changes(init) && (response.status === 502 || response.status === 504) && readProblem(text) === null) {
      throw new OutcomeUnknown()
    }
    throw new ServerError(response.status, text)
  }
  return response
}

export async function request(service: Service, path: string, init: RequestInit = { method: 'GET' }): Promise<string> {
  return bodyOf(await answered(service, path, init), init)
}

export type Download = { fileName: string | null; blob: Blob }

export async function download(service: Service, path: string): Promise<Download> {
  const response = await answered(service, path, { method: 'GET' })
  const fileName = /filename="([^"]+)"/.exec(response.headers.get('Content-Disposition') ?? '')?.[1] ?? null
  return { fileName, blob: await response.blob() }
}

export function parse<S extends z.ZodType>(text: string, schema: S): z.output<S> {
  if (text === '') throw new Error('The server returned an empty response. The backend did not process the request.')
  let json: unknown
  try {
    json = JSON.parse(text)
  } catch {
    throw new Error(`The response was not in the expected format.\n${text}`)
  }
  const parsed = schema.safeParse(json)
  if (!parsed.success) throw new Error(`The response was not in the expected format.\n${z.prettifyError(parsed.error)}`)
  return parsed.data
}

export async function call<S extends z.ZodType>(
  service: Service,
  path: string,
  schema: S,
  init?: RequestInit,
): Promise<z.output<S>> {
  return parse(await request(service, path, init), schema)
}
