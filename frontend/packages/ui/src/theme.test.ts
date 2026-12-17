import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

const read = (path: string) => readFileSync(resolve(import.meta.dirname, path), 'utf8')
const defined = (css: string) => new Set([...css.matchAll(/(--[a-z0-9-]+):/g)].map(([, name]) => name))
const used = (css: string) => [...new Set([...css.matchAll(/var\((--[a-z0-9-]+)\)/g)].map(([, name]) => name))]

const shared = ['console.css', 'publicId.css']
const sites = ['web', 'partner', 'developers', 'settlement'].map((site) => `../../../apps/${site}/src/styles.css`)

describe('the theme', () => {
  it('defines every token the shared styles and the sites use, apart from the colours a site names for itself', () => {
    const theme = defined(read('theme.css'))
    for (const file of [...shared, ...sites]) {
      const css = read(file)
      const own = defined(css)
      expect(
        used(css).filter((name) => !theme.has(name) && !own.has(name)),
        file,
      ).toEqual([])
    }
  })

  it('gives each colour of the light theme a dark one', () => {
    const theme = read('theme.css')
    const [light = '', dark = ''] = theme.split('@media (prefers-color-scheme: dark)')
    const colours = (css: string) =>
      [...css.matchAll(/(--[a-z-]+): (#[0-9a-f]{3,8}|rgb\([^)]*\));/g)].map(([, name]) => name).sort()

    expect(colours(dark)).toEqual(colours(light))
  })
})
