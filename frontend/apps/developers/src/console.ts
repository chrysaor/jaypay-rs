const localSite = 'http://localhost:8090'

export type SiteAddresses = { console: string; api: string }

export function siteAddresses(origin: string = window.location.origin): SiteAddresses {
  const url = new URL(origin)
  const site = url.hostname.startsWith('developers.') ? `${url.protocol}//app.${url.hostname.slice('developers.'.length)}` : localSite
  return { console: `${site}/merchant`, api: `${site}/api/payment` }
}
