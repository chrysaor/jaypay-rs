const localSite = 'http://localhost:8097'

export function payoutLimitPage(merchantId: string, origin: string = window.location.origin) {
  const { protocol, hostname } = new URL(origin)
  const site = hostname.startsWith('admin.') ? `${protocol}//settlement.${hostname.slice('admin.'.length)}` : localSite
  return `${site}/payout-limits?${new URLSearchParams({ merchant: merchantId }).toString()}`
}
