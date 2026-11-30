import { useEffect, useRef, type ReactNode } from 'react'
import { Link, Navigate, useLocation } from 'react-router'
import { beginSignIn } from '../keycloak'
import { useFinishSignIn, useSession } from '../session'

export function AuthCard({ title, children }: { title: string; children: ReactNode }) {
  return (
    <main className="auth">
      <div className="auth-card">
        <p className="brand">JayPay</p>
        <h1>{title}</h1>
        {children}
      </div>
    </main>
  )
}

export function SignInButton({ returnTo }: { returnTo: string }) {
  return (
    <button type="button" className="primary" onClick={() => void beginSignIn(returnTo)}>
      Sign in
    </button>
  )
}

export function SignInRedirect({ returnTo }: { returnTo: string }) {
  const started = useRef(false)
  useEffect(() => {
    if (started.current) return
    started.current = true
    void beginSignIn(returnTo, 'replace')
  }, [returnTo])
  return <p className="centered muted">Opening the sign-in page...</p>
}

export function SignInCard({ notice, returnTo }: { notice: string | null; returnTo: string }) {
  return (
    <AuthCard title="Sign in to JayPay">
      <div className="stack">
        {notice && (
          <p className="notice notice-info" role="status">
            {notice}
          </p>
        )}
        <SignInButton returnTo={returnTo} />
      </div>
      <p className="muted">
        New to JayPay? <Link to="/sign-up">Create an account</Link>
      </p>
    </AuthCard>
  )
}

export function SignIn() {
  const state = useSession()
  if (state.status === 'signed-in') return <Navigate to="/" replace />
  return <SignInCard notice={state.notice} returnTo="/" />
}

export function SignedOut() {
  return <SignInCard notice="You signed out." returnTo="/" />
}

export function Callback() {
  const { search } = useLocation()
  const signIn = useFinishSignIn(search)
  if (signIn.isPending) return <p className="centered muted">Signing in...</p>
  if (signIn.isError) {
    return (
      <AuthCard title="Sign in to JayPay">
        <div className="stack">
          <p className="notice notice-error" role="alert">
            {signIn.error.message}
          </p>
          <SignInButton returnTo="/" />
        </div>
      </AuthCard>
    )
  }
  return <Navigate to={signIn.data} replace />
}
