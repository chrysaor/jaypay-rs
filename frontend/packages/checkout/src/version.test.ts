import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

const read = (name: string) => readFileSync(new URL(`../${name}`, import.meta.url), 'utf8')

test('the README lists the version of the package first, and every version once', () => {
  const version = (JSON.parse(read('package.json')) as { version?: string }).version
  const section = read('README.md').split('\n## Versions\n')[1]?.split('\n## ')[0] ?? ''
  const listed = [...section.matchAll(/^\| `(\d+\.\d+\.\d+)` \|/gm)].map((row) => row[1])

  expect(version).toMatch(/^\d+\.\d+\.\d+$/)
  expect(listed[0]).toBe(version)
  expect(new Set(listed).size).toBe(listed.length)
})
