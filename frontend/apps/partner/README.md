# frontend-partner

A test site of a partner company, a React app that nginx serves as static files. It shows that a JayPay account signs a member in on another site, over OpenID Connect and over SAML. The browser reaches it and the partner realm of Keycloak through the [gateway](../../../docs/services.md#gateway).

## What it does

The site calls no JayPay service. It signs the visitor in and shows the claims of the ID token it received: the member id, the name and the email address.

- OIDC: the site sends the browser to the realm `customer` on the customer site, `http://localhost:8090`, as the public client `jaypay-partner-site` with PKCE, and trades the code at `/callback/oidc`.
- SAML: the site sends the browser to the realm `partner` on its own origin as the public client `partner-site`. That realm holds no passwords. Its identity provider `jaypay` sends a SAML request to the realm `customer`, checks the signature of the answer against the keys the realm `customer` publishes, links the partner account to the persistent name id of the assertion, which the realm `customer` keeps on the member as the attribute `saml.persistent.name.id.for.<partner realm>`, creates or updates that account from the name, the email address and the member id, with the email address as its username, and the site trades the code at `/callback/saml`.
- `/signed-out` is where Keycloak returns after sign-out.
