import { createHmac, timingSafeEqual } from 'node:crypto'

export type ReceivedWebhook = {
  signingSecret: string
  signature: string | null | undefined
  body: string | Uint8Array
  now?: Date
}

const TOLERANCE_SECONDS = 300
const signatures = /^[0-9a-f]{64}$/
const times = /^[0-9]{1,12}$/

export function webhookIsGenuine({ signingSecret, signature, body, now = new Date() }: ReceivedWebhook): boolean {
  if (signingSecret === '' || !signature) return false
  const parts = signature.split(',').map((part) => [part.slice(0, part.indexOf('=')), part.slice(part.indexOf('=') + 1)] as const)
  const time = parts.find(([name]) => name === 't')?.[1]
  if (time === undefined || !times.test(time)) return false
  if (Math.abs(Math.floor(now.getTime() / 1000) - Number(time)) > TOLERANCE_SECONDS) return false
  const expected = createHmac('sha256', signingSecret).update(`${time}.`).update(body).digest()
  return parts.some(([name, value]) => name === 'v1' && signatures.test(value) && timingSafeEqual(Buffer.from(value, 'hex'), expected))
}
