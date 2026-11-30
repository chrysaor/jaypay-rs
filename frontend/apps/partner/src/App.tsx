import { Link, Route, Routes } from 'react-router'
import { signIns } from './keycloak'
import { Claims } from './screens/Claims'
import { Callback, SignInCard } from './screens/SignIn'
import { useVisit } from './session'

function Home() {
  const visit = useVisit()
  return visit ? <Claims visit={visit} /> : <SignInCard />
}

function NotFound() {
  return (
    <main className="centered">
      <h1>Page not found</h1>
      <Link to="/">Back to the partner test site</Link>
    </main>
  )
}

export function App() {
  return (
    <Routes>
      <Route index element={<Home />} />
      <Route path="/signed-out" element={<SignInCard notice="You signed out." />} />
      {signIns.map((signIn) => (
        <Route key={signIn.method} path={signIn.callbackPath} element={<Callback signIn={signIn} />} />
      ))}
      <Route path="*" element={<NotFound />} />
    </Routes>
  )
}
