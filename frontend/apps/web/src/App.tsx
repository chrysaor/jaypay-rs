import { useTimeZone } from '@jaypay/ui/timeZone'
import { Link, Route, Routes } from 'react-router'
import { MemberLayout, MemberShell } from './MemberLayout'
import { ApiKeys } from './merchant/ApiKeys'
import { MerchantLayout } from './merchant/MerchantLayout'
import { Overview } from './merchant/Overview'
import { PaymentDetail } from './merchant/PaymentDetail'
import { Payments } from './merchant/Payments'
import { PayoutAccount } from './merchant/PayoutAccount'
import { Refunds } from './merchant/Refunds'
import { StatementScreen } from './merchant/StatementScreen'
import { Webhooks } from './merchant/Webhooks'
import { BankAccount } from './screens/BankAccount'
import { Checkout } from './screens/Checkout'
import { History } from './screens/History'
import { Pay } from './screens/Pay'
import { Send } from './screens/Send'
import { Callback, SignedOut, SignIn } from './screens/SignIn'
import { SignUp } from './screens/SignUp'
import { Wallet } from './screens/Wallet'

function NotFound() {
  return (
    <main className="centered">
      <h1>Page not found</h1>
      <Link to="/">Back to JayPay</Link>
    </main>
  )
}

export function App() {
  useTimeZone()
  return (
    <Routes>
      <Route path="/callback" element={<Callback />} />
      <Route path="/signed-out" element={<SignedOut />} />
      <Route path="/sign-in" element={<SignIn />} />
      <Route path="/sign-up" element={<SignUp />} />
      <Route element={<MemberLayout />}>
        <Route element={<MemberShell />}>
          <Route index element={<Wallet />} />
          <Route path="history" element={<History />} />
          <Route path="account" element={<BankAccount />} />
          <Route path="send" element={<Send />} />
          <Route path="pay" element={<Pay />} />
          <Route path="checkout/:sessionId" element={<Checkout />} />
        </Route>
        <Route path="merchant" element={<MerchantLayout />}>
          <Route index element={<Overview />} />
          <Route path="payments" element={<Payments />} />
          <Route path="payments/:publicId" element={<PaymentDetail />} />
          <Route path="payout-account" element={<PayoutAccount />} />
          <Route path="statement" element={<StatementScreen />} />
          <Route path="refunds" element={<Refunds />} />
          <Route path="webhooks" element={<Webhooks />} />
          <Route path="api-keys" element={<ApiKeys />} />
        </Route>
      </Route>
      <Route path="*" element={<NotFound />} />
    </Routes>
  )
}
