import { Link, NavLink, Route, Routes } from 'react-router'
import { Orders } from './screens/Orders'
import { Return } from './screens/Return'
import { Shop } from './screens/Shop'

function NotFound() {
  return (
    <section className="panel">
      <h1>Page not found</h1>
      <Link to="/">Back to the shop</Link>
    </section>
  )
}

export function App() {
  return (
    <>
      <header className="topbar">
        <Link to="/" className="brand">
          Third Shelf Coffee Goods
        </Link>
        <nav aria-label="Shop">
          <NavLink to="/" end>
            Shop
          </NavLink>
          <NavLink to="/orders">Orders</NavLink>
        </nav>
      </header>
      <main className="content">
        <Routes>
          <Route index element={<Shop />} />
          <Route path="/orders" element={<Orders />} />
          <Route path="/orders/return" element={<Return />} />
          <Route path="*" element={<NotFound />} />
        </Routes>
      </main>
      <footer className="footer">A demo shop. Nothing is shipped, and only a JayPay test wallet is charged.</footer>
    </>
  )
}
