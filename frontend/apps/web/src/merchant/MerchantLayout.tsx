import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { TimeZoneSetting } from '@jaypay/ui/TimeZoneSetting'
import { useQuery } from '@tanstack/react-query'
import { Link, NavLink, Outlet } from 'react-router'
import { findMerchantOf } from '../api/merchant'
import { Admission } from './Admission'
import { useMember, useSignOut } from '../session'

const menu = [
  { to: '/merchant', label: 'Overview' },
  { to: '/merchant/payments', label: 'Payments and payouts' },
  { to: '/merchant/payout-account', label: 'Payout account' },
  { to: '/merchant/statement', label: 'Statement' },
  { to: '/merchant/refunds', label: 'Refunds' },
  { to: '/merchant/webhooks', label: 'Webhooks' },
  { to: '/merchant/api-keys', label: 'API keys' },
]

export function MerchantLayout() {
  const session = useMember()
  const signOut = useSignOut(session.tokens)
  const merchant = useQuery({ queryKey: ['merchant', session.membershipId], queryFn: () => findMerchantOf(session.membershipId) })
  return (
    <div className="console">
      <aside className="sidebar">
        <Link to="/merchant" className="console-brand">
          JayPay <span>Merchant</span>
        </Link>
        {merchant.data ? (
          <nav aria-label="Merchant menu">
            {menu.map((item) => (
              <NavLink key={item.to} to={item.to} end>
                {item.label}
              </NavLink>
            ))}
          </nav>
        ) : null}
        <div className="console-account">
          {merchant.data ? (
            <span className="console-account-name">Merchant {merchant.data.merchantId}</span>
          ) : null}
          <TimeZoneSetting />
          <Link to="/">Back to wallet</Link>
          <button type="button" className="link-button" onClick={signOut}>
            Sign out
          </button>
        </div>
      </aside>
      <main className="console-content">
        <h1>Merchant console</h1>
        {merchant.isPending ? <p className="muted">Loading...</p> : null}
        <ErrorNotice error={merchant.error} />
        {merchant.data === null ? (
          <Admission membershipId={session.membershipId} />
        ) : null}
        {merchant.data ? (
          <>
            <p className="muted">
              Merchant {merchant.data.merchantId}, fee {String(merchant.data.feeRateBasisPoints / 100)}%, {merchant.data.merchantStatus.toLowerCase()}
            </p>
            <Outlet context={session} />
          </>
        ) : null}
      </main>
    </div>
  )
}
