import { findMembership } from '@jaypay/api/membership'
import { TimeZoneSetting } from '@jaypay/ui/TimeZoneSetting'
import { useQuery } from '@tanstack/react-query'
import { Link, NavLink, Outlet, useLocation } from 'react-router'
import { SignInCard, SignInRedirect } from './screens/SignIn'
import { isReturning, useKeepFresh, useMember, useSession, useSignOut, type Session } from './session'

const menu = [
  { to: '/', label: 'Wallet' },
  { to: '/history', label: 'History' },
  { to: '/account', label: 'Bank account' },
  { to: '/send', label: 'Send' },
  { to: '/pay', label: 'Pay' },
]

function MemberName({ membershipId }: { membershipId: string }) {
  const membership = useQuery({ queryKey: ['membership', membershipId], queryFn: () => findMembership(membershipId) })
  return <span className="member-name">{membership.data?.name ?? `Member ${membershipId}`}</span>
}

function SignedIn({ session }: { session: Session }) {
  useKeepFresh(session.tokens)
  return <Outlet context={session} />
}

export function MemberShell() {
  const session = useMember()
  const membership = useQuery({ queryKey: ['membership', session.membershipId], queryFn: () => findMembership(session.membershipId) })
  const signOut = useSignOut(session.tokens)
  const { pathname } = useLocation()
  return (
    <div className="shell">
      <header className="topbar">
        <Link to="/" className="brand">
          JayPay
        </Link>
        <nav aria-label="Main menu">
          {menu.map((item) => (
            <NavLink key={item.to} to={item.to} end>
              {item.label}
            </NavLink>
          ))}
          {membership.data?.corp ? <NavLink to="/merchant">Merchant</NavLink> : null}
        </nav>
        <div className="member">
          <MemberName membershipId={session.membershipId} />
          <button type="button" className="link-button" onClick={signOut}>
            Sign out
          </button>
        </div>
      </header>
      <main className="content">
        {membership.data?.valid === false ? (
          <p className="notice notice-info">
            Link a bank account to start. You can add, send, receive and pay money once it is linked.
            {pathname === '/account' ? null : (
              <>
                {' '}
                <Link to="/account">Link a bank account</Link>
              </>
            )}
          </p>
        ) : null}
        <Outlet context={session} />
      </main>
      <footer className="member-footer">
        <TimeZoneSetting />
      </footer>
    </div>
  )
}

export function MemberLayout() {
  const state = useSession()
  const location = useLocation()
  const returnTo = location.pathname + location.search
  if (state.status === 'signed-in') return <SignedIn session={state.session} />
  if (!state.notice && isReturning()) return <SignInRedirect returnTo={returnTo} />
  return <SignInCard notice={state.notice} returnTo={returnTo} />
}
