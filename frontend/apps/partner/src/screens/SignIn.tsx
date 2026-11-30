import { Navigate, useLocation } from 'react-router'
import { signIns, type SignIn } from '../keycloak'
import { useFinishSignIn } from '../session'

export function SignInCard({ notice = null, error = null }: { notice?: string | null; error?: string | null }) {
  return (
    <main className="auth">
      <div className="auth-card">
        <p className="brand">Partner test site</p>
        <h1>Sign in with your JayPay account</h1>
        <div className="stack">
          {notice && (
            <p className="notice notice-info" role="status">
              {notice}
            </p>
          )}
          {error && (
            <p className="notice notice-error" role="alert">
              {error}
            </p>
          )}
          {signIns.map((signIn) => (
            <div key={signIn.method} className="method">
              <button type="button" className="primary" onClick={() => void signIn.beginSignIn('/')}>
                Sign in over {signIn.label}
              </button>
              <p className="hint muted">{signIn.route}</p>
            </div>
          ))}
        </div>
        <p className="muted">Signed in at the JayPay site already? You get in without a password.</p>
      </div>
    </main>
  )
}

export function Callback({ signIn }: { signIn: SignIn }) {
  const { search } = useLocation()
  const result = useFinishSignIn(signIn, search)
  if (result.isPending) return <p className="centered muted">Signing in...</p>
  if (result.isError) return <SignInCard error={result.error.message} />
  return <Navigate to="/" replace />
}
