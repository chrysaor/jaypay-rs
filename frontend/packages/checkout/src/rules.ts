const sessionIds = /^cs_[0-9a-f]{32}$/
const thisMachine = new Set(['localhost', '127.0.0.1', '[::1]'])

export function isSessionId(value: string) {
  return sessionIds.test(value)
}

export function parsedAddress(value: string): URL | null {
  let url: URL
  try {
    url = new URL(value)
  } catch {
    return null
  }
  const allowed = url.protocol === 'https:' || (url.protocol === 'http:' && thisMachine.has(url.hostname))
  return allowed && url.username === '' && url.password === '' ? url : null
}

export function under(base: URL, path: string) {
  const url = new URL(base)
  url.pathname = `${base.pathname.replace(/\/+$/, '')}${path}`
  return url.toString()
}
