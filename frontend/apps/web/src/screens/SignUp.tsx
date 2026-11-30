import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { useMutation } from '@tanstack/react-query'
import { Link } from 'react-router'
import { registerMembership } from '../api/auth'
import { AuthCard, SignInButton } from './SignIn'

export function SignUp() {
  const signUp = useMutation({ mutationFn: registerMembership })
  return (
    <AuthCard title="Create your account">
      {signUp.data ? (
        <div className="stack">
          <p className="notice notice-success" role="status">
            Your account is ready. Your membership ID is <strong>{signUp.data.membershipId}</strong>. Sign in with{' '}
            {signUp.data.email} and your password.
          </p>
          <SignInButton returnTo="/" />
        </div>
      ) : (
        <form
          className="stack"
          onSubmit={(event) => {
            const form = readForm(event)
            signUp.mutate({
              name: form.text('name'),
              email: form.text('email'),
              address: form.text('address'),
              corp: form.checked('corp'),
              password: form.raw('password'),
            })
          }}
        >
          <label>
            Name
            <input name="name" autoComplete="name" required />
          </label>
          <label>
            Email
            <input name="email" type="email" autoComplete="email" required />
          </label>
          <label>
            Password
            <input name="password" type="password" autoComplete="new-password" aria-describedby="password-rule" required />
          </label>
          <p id="password-rule" className="muted hint">
            At least 12 characters, with an upper-case letter, a lower-case letter, a digit and a symbol.
          </p>
          <label>
            Address
            <input name="address" autoComplete="address-level1" required />
          </label>
          <label className="check">
            <input name="corp" type="checkbox" />
            Corporate account
          </label>
          <button className="primary" disabled={signUp.isPending}>
            Create account
          </button>
          <ErrorNotice error={signUp.error} />
        </form>
      )}
      <p className="muted">
        Already a member? <Link to="/sign-in">Sign in</Link>
      </p>
    </AuthCard>
  )
}
