import { TimeZoneSetting } from '@jaypay/ui/TimeZoneSetting'
import { useTimeZone } from '@jaypay/ui/timeZone'
import { Link, Navigate, NavLink, Outlet, Route, Routes, useLocation } from 'react-router'
import { groupLabels, roleLabels } from './roles'
import { Callback, NoRole, SignedOut, SignInAgain, SignInRedirect } from './screens/SignIn'
import { useKeepFresh, useSession, useSignOut, useStaff, type Session } from './session'
import { opens, views, type View } from './views'

function Site({ session }: { session: Session }) {
  const signOut = useSignOut(session.tokens)
  useKeepFresh(session.tokens)
  const { staff } = session
  return (
    <div className="console">
      <aside className="sidebar">
        <Link to="/" className="brand">
          JayPay <span>Settlement</span>
        </Link>
        <nav aria-label="Settlement menu">
          {views
            .filter((view) => opens(view, staff))
            .map((view) => (
              <NavLink key={view.name} to={`/${view.name}`}>
                {view.label}
              </NavLink>
            ))}
        </nav>
        <div className="staff">
          <span className="staff-name">{staff.username}</span>
          <span className="staff-role">{roleLabels[staff.role]}</span>
          <span className="staff-role">{staff.groups.map((group) => groupLabels[group]).join(', ')}</span>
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
      return <Site session={state.session} />
    case 'no-role':
      return <NoRole tokens={state.tokens} username={state.username} hasRole={state.hasRole} />
    case 'signed-out':
      return state.notice ? <SignInAgain notice={state.notice} returnTo={returnTo} /> : <SignInRedirect returnTo={returnTo} />
  }
}

function Start() {
  const { staff } = useStaff()
  const first = views.find((view) => opens(view, staff))
  return first ? <Navigate to={`/${first.name}`} replace /> : <p className="empty">No view of the settlement site is open to you.</p>
}

function Opened({ view }: { view: View }) {
  const { staff } = useStaff()
  if (!opens(view, staff)) {
    return (
      <>
        <h1>Not open to you</h1>
        <p className="summary">
          {view.label} opens to {view.groups.map((group) => groupLabels[group]).join(', ')} from the role{' '}
          {roleLabels[view.role]}.
        </p>
      </>
    )
  }
  const Screen = view.screen
  return <Screen />
}

function NotFound() {
  return (
    <>
      <h1>Page not found</h1>
      <Link to="/">Back to the settlement site</Link>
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
        <Route index element={<Start />} />
        {views.map((view) => (
          <Route key={view.name} path={view.name} element={<Opened view={view} />} />
        ))}
        <Route path="*" element={<NotFound />} />
      </Route>
    </Routes>
  )
}
