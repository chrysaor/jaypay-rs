import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { expect, test } from 'vitest'

const app = resolve(import.meta.dirname, '..')

function parsed(file: string, type: DOMParserSupportedType) {
  return new DOMParser().parseFromString(readFileSync(resolve(app, file), 'utf8'), type)
}

test('the page names an SVG icon that the site serves from its root', () => {
  const link = parsed('index.html', 'text/html').querySelector('link[rel="icon"]')

  expect(link?.getAttribute('href')).toBe('/favicon.svg')
  expect(link?.getAttribute('type')).toBe('image/svg+xml')
  expect(parsed('public/favicon.svg', 'image/svg+xml').documentElement.localName).toBe('svg')
})

test('the icon draws itself, without a script or a file from elsewhere', () => {
  const icon = parsed('public/favicon.svg', 'image/svg+xml')

  expect(icon.querySelector('parsererror')).toBeNull()
  expect(icon.querySelector('script, image, use, style, foreignObject')).toBeNull()
  expect(readFileSync(resolve(app, 'public/favicon.svg'), 'utf8')).not.toContain('href')
})
