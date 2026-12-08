import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useQuery } from '@tanstack/react-query'
import { NavLink, Outlet } from 'react-router'
import { findMerchantOf } from '../api/merchant'
import { useMember } from '../session'

const menu = [
  { to: '/merchant', label: 'Overview' },
  { to: '/merchant/payments', label: 'Payments and payouts' },
  { to: '/merchant/statement', label: 'Statement' },
  { to: '/merchant/refunds', label: 'Refunds' },
  { to: '/merchant/webhooks', label: 'Webhooks' },
  { to: '/merchant/api-keys', label: 'API keys' },
]

export function MerchantLayout() {
  const session = useMember()
  const merchant = useQuery({ queryKey: ['merchant', session.membershipId], queryFn: () => findMerchantOf(session.membershipId) })
  return (
    <>
      <h1>Merchant console</h1>
      {merchant.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={merchant.error} />
      {merchant.data === null ? (
        <Card title="Not a merchant">
          <p className="muted">This member is not a merchant of JayPay. A corporate member becomes a merchant when JayPay enrolls it.</p>
        </Card>
      ) : null}
      {merchant.data ? (
        <>
          <p className="muted">
            Merchant {merchant.data.merchantId}, fee {String(merchant.data.feeRateBasisPoints / 100)}%, {merchant.data.merchantStatus.toLowerCase()}
          </p>
          <nav aria-label="Merchant menu" className="subnav">
            {menu.map((item) => (
              <NavLink key={item.to} to={item.to} end>
                {item.label}
              </NavLink>
            ))}
          </nav>
          <Outlet context={session} />
        </>
      ) : null}
    </>
  )
}
