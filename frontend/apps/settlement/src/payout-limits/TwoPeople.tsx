const runbook = 'https://github.com/chrysaor/jaypay-rs/blob/main/docs/runbooks/payout-budget-limits.md'

export function TwoPeople({ why }: { why: string }) {
  return (
    <div className="notice notice-info" role="note" aria-label="A change by two people">
      <p>{why}</p>
      <p>
        Two people change it, and not on this page: one asks for the limit and another approves it, while every payout is
        stopped. Follow the runbook <a href={runbook}>Change the limits of the payouts</a>.
      </p>
    </div>
  )
}
