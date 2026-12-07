import { useEffect, useRef, type ReactNode } from 'react'
import { Navigate, useLocation } from 'react-router'
import { beginSignIn, type Tokens } from '../keycloak'
import { useFinishSignIn, useSignOut } from '../session'

function AuthCard({ title, children }: { title: string; children: ReactNode }) {
  return (
    <main className="auth">
      <div className="auth-card stack">
        <p className="brand">
          JayPay <span>Settlement</span>
        </p>
        <h1>{title}</h1>
        {children}
      </div>
    </main>
  )
}

function SignInButton({ returnTo }: { returnTo: string }) {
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
  return <p className="muted loading">Opening the sign-in page...</p>
}

export function SignInAgain({ notice, returnTo }: { notice: string; returnTo: string }) {
  return (
    <AuthCard title="Sign in to JayPay Settlement">
      <p className="notice notice-info" role="status">
        {notice}
      </p>
      <SignInButton returnTo={returnTo} />
    </AuthCard>
  )
}

export function SignedOut() {
  return <SignInAgain notice="You signed out." returnTo="/" />
}

export function NoRole({ tokens, username, hasRole }: { tokens: Tokens; username: string; hasRole: boolean }) {
  const signOut = useSignOut(tokens)
  return (
    <AuthCard title="No access to JayPay Settlement">
      <p className="notice notice-info" role="status">
        {hasRole
          ? `${username} is in no settlement group. Ask an admin to put the account in the finance, merchant operations or risk group.`
          : `${username} has no settlement role. Ask an admin to give the account the settlement viewer, operator or manager role.`}
      </p>
      <button type="button" className="primary" onClick={signOut}>
        Sign out
      </button>
    </AuthCard>
  )
}

export function Callback() {
  const { search } = useLocation()
  const signIn = useFinishSignIn(search)
  if (signIn.isPending) return <p className="muted loading">Signing in...</p>
  if (signIn.isError) {
    return (
      <AuthCard title="Sign in to JayPay Settlement">
        <p className="notice notice-error" role="alert">
          {signIn.error.message}
        </p>
        <SignInButton returnTo="/" />
      </AuthCard>
    )
  }
  return <Navigate to={signIn.data} replace />
}
