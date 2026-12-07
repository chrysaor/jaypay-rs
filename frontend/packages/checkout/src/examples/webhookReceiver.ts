import { webhookIsGenuine } from '../server'

export type WebhookEvent = { id: string; type: string; createdAt: string; data: unknown }

const seen = new Set<string>()

export function takeWebhook(headers: Record<string, string | undefined>, rawBody: string, handle: (event: WebhookEvent) => void): number {
  const signingSecret = process.env.JAYPAY_WEBHOOK_SIGNING_SECRET
  if (!signingSecret) throw new Error('Set JAYPAY_WEBHOOK_SIGNING_SECRET.')
  if (!webhookIsGenuine({ signingSecret, signature: headers['jaypay-signature'], body: rawBody })) return 400
  const eventId = headers['jaypay-event-id']
  if (!eventId) return 400
  if (seen.has(eventId)) return 200
  handle(JSON.parse(rawBody) as WebhookEvent)
  seen.add(eventId)
  return 200
}
