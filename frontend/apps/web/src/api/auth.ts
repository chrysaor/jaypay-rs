import { call, postJson } from '@jaypay/api/client'
import { membershipSchema } from '@jaypay/api/membership'

export type NewMembership = { name: string; email: string; address: string; corp: boolean; password: string }

export function registerMembership(input: NewMembership) {
  return call('membership', '/memberships', membershipSchema, postJson(input))
}
