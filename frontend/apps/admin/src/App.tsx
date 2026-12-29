import { TimeZoneSetting } from '@jaypay/ui/TimeZoneSetting'
import { useTimeZone } from '@jaypay/ui/timeZone'
import { Link, Navigate, NavLink, Outlet, Route, Routes, useLocation } from 'react-router'
import { roles } from './permissions'
import { Approvals } from './screens/Approvals'
import { BankStatement } from './screens/BankStatement'
import { EventFlow } from './screens/EventFlow'
import { Ledger } from './screens/Ledger'
import { MemberDetail } from './screens/MemberDetail'
import { Members } from './screens/Members'
import { MyAccount } from './screens/MyAccount'
import { ParkedRecords } from './screens/ParkedRecords'
import { PaymentLedgerCheck } from './screens/PaymentLedgerCheck'
import { PayoutBatches } from './screens/PayoutBatches'
import { RegionalMoney } from './screens/RegionalMoney'
import { RemittanceLedgerCheck } from './screens/RemittanceLedgerCheck'
import { Reviews } from './screens/Reviews'
import { ScheduledJobs } from './screens/ScheduledJobs'
import { Settlement } from './screens/Settlement'
import { TopUpLedgerCheck } from './screens/TopUpLedgerCheck'
import { Callback, NoRole, SignedOut, SignInAgain, SignInRedirect } from './screens/SignIn'
import { useKeepFresh, useSession, useSignOut, type Session } from './session'

const menu = [
  { to: '/members', label: 'Members' },
  { to: '/event-flow', label: 'Event flow' },
  { to: '/settlement', label: 'Settlement' },
  { to: '/payout-batches', label: 'Payout batches' },
  { to: '/ledger', label: 'Ledger' },
  { to: '/bank-statement', label: 'Bank statement' },
  { to: '/top-up-ledger-check', label: 'Top-up ledger check' },
  { to: '/remittance-ledger-check', label: 'Remittance ledger check' },
  { to: '/payment-ledger-check', label: 'Payment ledger check' },
  { to: '/scheduled-jobs', label: 'Scheduled jobs' },
  { to: '/reviews', label: 'Reviews' },
  { to: '/parked-records', label: 'Parked records' },
  { to: '/approvals', label: 'Approvals' },
  { to: '/money', label: 'Regional money' },
  { to: '/account', label: 'My account' },
]

function Console({ session }: { session: Session }) {
  const signOut = useSignOut(session.tokens)
  useKeepFresh(session.tokens)
  return (
    <div className="console">
      <aside className="sidebar">
        <Link to="/" className="brand">
          JayPay <span>Admin</span>
        </Link>
        <nav aria-label="Admin menu">
          {menu.map((item) => (
            <NavLink key={item.to} to={item.to}>
              {item.label}
            </NavLink>
          ))}
        </nav>
        <div className="staff">
          <span className="staff-name">{session.staff.username}</span>
          <span className="staff-role">{roles[session.staff.role].label}</span>
          <TimeZoneSetting />
          <button type="button" className="link-button" onClick={signOut}>
            Sign out
          </button>
        </div>
      </aside>
      <main className="content">
        <Outlet context={session} />
      </main>
    </div>
  )
}

function SignedIn() {
  const state = useSession()
  const location = useLocation()
  const returnTo = location.pathname + location.search
  switch (state.status) {
    case 'signed-in':
      return <Console session={state.session} />
    case 'no-role':
      return <NoRole tokens={state.tokens} username={state.username} />
    case 'signed-out':
      return state.notice ? <SignInAgain notice={state.notice} returnTo={returnTo} /> : <SignInRedirect returnTo={returnTo} />
  }
}

function NotFound() {
  return (
    <>
      <h1>Page not found</h1>
      <Link to="/">Back to the console</Link>
    </>
  )
}

export function App() {
  useTimeZone()
  return (
    <Routes>
      <Route path="/callback" element={<Callback />} />
      <Route path="/signed-out" element={<SignedOut />} />
      <Route element={<SignedIn />}>
        <Route index element={<Navigate to="/members" replace />} />
        <Route path="members" element={<Members />} />
        <Route path="members/:membershipId" element={<MemberDetail />} />
        <Route path="money" element={<RegionalMoney />} />
        <Route path="settlement" element={<Settlement />} />
        <Route path="payout-batches" element={<PayoutBatches />} />
        <Route path="ledger" element={<Ledger />} />
        <Route path="bank-statement" element={<BankStatement />} />
        <Route path="top-up-ledger-check" element={<TopUpLedgerCheck />} />
        <Route path="remittance-ledger-check" element={<RemittanceLedgerCheck />} />
        <Route path="payment-ledger-check" element={<PaymentLedgerCheck />} />
        <Route path="scheduled-jobs" element={<ScheduledJobs />} />
        <Route path="reviews" element={<Reviews />} />
        <Route path="parked-records" element={<ParkedRecords />} />
        <Route path="approvals" element={<Approvals />} />
        <Route path="event-flow" element={<EventFlow />} />
        <Route path="account" element={<MyAccount />} />
        <Route path="*" element={<NotFound />} />
      </Route>
    </Routes>
  )
}
