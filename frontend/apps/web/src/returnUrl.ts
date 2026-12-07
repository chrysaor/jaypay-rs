const thisMachine = ['localhost', '127.0.0.1']

export function returnAddress(returnUrl: string, sessionId: string) {
  if (!/^https?:\/\/[^/]/i.test(returnUrl)) return null
  let address: URL
  try {
    address = new URL(returnUrl)
  } catch {
    return null
  }
  const plainHere = address.protocol === 'http:' && thisMachine.includes(address.hostname)
  if (address.protocol !== 'https:' && !plainHere) return null
  if (address.username !== '' || address.password !== '') return null
  address.searchParams.set('sessionId', sessionId)
  return address.href
}
