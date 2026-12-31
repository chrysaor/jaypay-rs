import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { expect, test } from 'vitest'
import { banks } from './banks'

const source = readFileSync(
  resolve(import.meta.dirname, '../../../../backend/services/banking-service/src/domain/payout_account.rs'),
  'utf8',
)

test('the banks a form offers are the banks banking-service takes, with the same codes, names and order', () => {
  const [, size = '', rows = ''] = /^const BANKS: \[\(&str, &str\); (\d+)\] = \[\n([\s\S]*?)^\];/m.exec(source) ?? []
  const listed = [...rows.matchAll(/\("([^"]+)", "([^"]+)"\)/g)].map(([, code, name]) => ({ code, name }))
  expect(listed.length).toBeGreaterThan(0)
  expect(listed).toHaveLength(Number(size))
  expect(banks).toEqual(listed)
})
