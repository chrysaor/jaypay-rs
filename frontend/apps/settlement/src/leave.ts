import type { Departure } from '@jaypay/api/oidc'

export function leaveFor(url: string, departure: Departure) {
  if (departure === 'replace') window.location.replace(url)
  else window.location.assign(url)
}
