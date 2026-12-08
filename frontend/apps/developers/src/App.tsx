import { Link, NavLink, Route, Routes } from 'react-router'
import { Account } from './pages/Account'
import { ApiKeys } from './pages/ApiKeys'
import { Errors } from './pages/Errors'
import { Sdk } from './pages/Sdk'
import { Sessions } from './pages/Sessions'
import { Start } from './pages/Start'
import { Webhooks } from './pages/Webhooks'

const pages = [
  { path: '/', title: 'Take a payment', element: <Start /> },
  { path: '/api-keys', title: 'API keys', element: <ApiKeys /> },
  { path: '/checkout-sessions', title: 'Checkout sessions', element: <Sessions /> },
  { path: '/webhooks', title: 'Webhooks', element: <Webhooks /> },
  { path: '/errors', title: 'Errors', element: <Errors /> },
  { path: '/sdk', title: 'The SDK', element: <Sdk /> },
  { path: '/account', title: 'Your keys and payments', element: <Account /> },
]

function NotFound() {
  return (
    <article>
      <h1>Page not found</h1>
      <Link to="/">Back to the start</Link>
    </article>
  )
}

export function App() {
  return (
    <div className="layout">
      <header className="topbar">
        <Link to="/" className="brand">
          JayPay for developers
        </Link>
      </header>
      <nav aria-label="Documentation" className="sidebar">
        {pages.map((page) => (
          <NavLink key={page.path} to={page.path} end>
            {page.title}
          </NavLink>
        ))}
      </nav>
      <main className="content">
        <Routes>
          {pages.map((page) => (
            <Route key={page.path} path={page.path} element={page.element} />
          ))}
          <Route path="*" element={<NotFound />} />
        </Routes>
      </main>
    </div>
  )
}
