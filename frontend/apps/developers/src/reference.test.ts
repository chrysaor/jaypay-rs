import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { describe, expect, test } from 'vitest'
import { apiKeyFields, endpoints, errors, merchantLimitPerMinute, scopes, sessionExample, sessionFields, sessionStatuses, webhookEvents } from './reference'

const repository = resolve(import.meta.dirname, '../../../..')
const contract = readFileSync(join(repository, 'docs/api-contract.md'), 'utf8')

function sourceOf(directory: string): string {
  return readdirSync(directory, { withFileTypes: true })
    .map((entry) => {
      const path = join(directory, entry.name)
      if (entry.isDirectory()) return sourceOf(path)
      return entry.name.endsWith('.rs') ? readFileSync(path, 'utf8') : ''
    })
    .join('\n')
}

const paymentService = sourceOf(join(repository, 'backend/services/payment-service/src'))

function section(method: string, path: string) {
  const start = contract.indexOf(`### ${method} \`${path}\`\n`)
  if (start < 0) throw new Error(`docs/api-contract.md has no ${method} ${path}`)
  const end = contract.indexOf('\n### ', start + 1)
  return contract.slice(start, end < 0 ? undefined : end)
}

function fieldsOf(table: string) {
  return Object.fromEntries([...table.matchAll(/^\| `([^`]+)` \| `([^`]+)` \|$/gm)].map((row) => [row[1] ?? '', row[2] ?? '']))
}

function bodies(method: string, path: string) {
  const [request = '', response = ''] = section(method, path).split('Response body:')
  return { request: fieldsOf(request.slice(request.indexOf('Request body:'))), response: fieldsOf(response) }
}

describe('the reference of the developer site', () => {
  test('names the fields of every endpoint as docs/api-contract.md does', () => {
    expect(endpoints.map((endpoint) => `${endpoint.method} ${endpoint.path}`)).toEqual(['POST /checkout/sessions', 'GET /checkout/sessions/{sessionId}'])
    for (const endpoint of endpoints) {
      const contracted = bodies(endpoint.method, endpoint.path)

      expect(endpoint.request.map((field) => field.name).sort(), endpoint.path).toEqual(Object.keys(contracted.request).sort())
      expect(sessionFields.map((field) => field.name).sort(), endpoint.path).toEqual(Object.keys(contracted.response).sort())
    }
  })

  test('names the statuses of a session as docs/api-contract.md does', () => {
    const contracted = bodies('GET', '/checkout/sessions/{sessionId}').response.status

    expect(contracted).toBe(`one of ${sessionStatuses.map((status) => status.name).join(', ')}`)
  })

  test('shows an example session with exactly the fields of the contract', () => {
    expect(Object.keys(sessionExample).sort()).toEqual(sessionFields.map((field) => field.name).sort())
    expect(sessionStatuses.map((status) => status.name)).toContain(sessionExample.status)
  })

  test('names the fields of a listed API key as docs/api-contract.md does', () => {
    const contracted = Object.keys(bodies('GET', '/merchants/{merchantId}/api-keys').response)
      .filter((name) => name.startsWith('keys[].'))
      .map((name) => name.slice('keys[].'.length))

    expect(apiKeyFields.map((field) => field.name).sort()).toEqual(contracted.sort())
  })

  test('names only error codes, scopes and events that payment-service holds', () => {
    for (const name of [...errors.map((error) => error.code), ...scopes.map((scope) => scope.name), ...webhookEvents.map((event) => event.name)]) {
      expect(paymentService, name).toContain(`"${name}"`)
    }
  })

  test('names the limit of the gateway for requests with a key', () => {
    const values = readFileSync(join(repository, 'deploy/charts/gateway/values.yaml'), 'utf8')

    expect(values).toContain(`merchantLimit: { requests: ${String(merchantLimitPerMinute)}, unit: Minute }`)
  })
})
