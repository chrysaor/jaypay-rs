import { oidcClient } from '@jaypay/api/oidc'
import { leaveFor } from './leave'

const jayPayUrl = 'http://localhost:8090'

type Setting = {
  method: string
  label: string
  route: string
  realm: string
  clientId: string
  authParams?: Record<string, string>
  origin?: string
}

function signInFor({ method, label, route, realm, clientId, authParams, origin }: Setting) {
  const callbackPath = `/callback/${method}`
  const client = oidcClient({
    realm,
    clientId,
    authParams,
    origin,
    callbackPath,
    pendingKey: `jaypay.partner.sign-in.${method}`,
    leave: (url, departure) => {
      leaveFor(url, departure)
    },
  })
  return { method, label, route, callbackPath, ...client }
}

export const signIns = [
  signInFor({
    method: 'oidc',
    label: 'OIDC',
    route: 'The JayPay realm signs you in directly over OpenID Connect.',
    realm: 'customer',
    clientId: 'jaypay-partner-site',
    origin: jayPayUrl,
  }),
  signInFor({
    method: 'saml',
    label: 'SAML',
    route: 'The partner realm signs you in after the JayPay realm vouches for you over SAML.',
    realm: 'partner',
    clientId: 'partner-site',
    authParams: { kc_idp_hint: 'jaypay' },
  }),
]

export type SignIn = (typeof signIns)[number]
