const reasons: Record<string, string> = {
  MERCHANT_SWITCHED_OFF: 'Your merchant is switched off',
  MERCHANT_NOT_RECONCILED: 'Your payments do not reconcile yet',
  NO_BANK_ACCOUNT: 'No bank account is registered',
  BANK_ACCOUNT_NOT_VALID: 'Your bank account is not valid',
  LEDGER_REFUSED: 'The ledger refused the payout',
  PAYMENT_DEBIT_NOT_IN_LEDGER: 'The ledger does not hold the payment',
  PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT: 'The ledger holds the payment for another merchant',
  PAYMENT_DEBIT_OF_ANOTHER_AMOUNT: 'The ledger holds another amount',
  PAYMENT_DEBIT_OF_ANOTHER_FEE: 'The ledger holds another fee',
  ENTRY_NOT_POSTABLE: 'The ledger could not record the payout, and an operator settles it again',
  PAYOUT_UNCONFIRMED: 'The bank has not confirmed the payout',
  PAYOUT_PROCESSING: 'The bank is processing the payout',
  PAYOUT_NEEDS_REVIEW: 'An operator reviews the payout',
  PAYOUT_NOT_SENT: 'The payout was not sent and is sent again',
  PAYOUT_REFUSED: 'The bank refused the payout',
  PAYOUT_NOT_SETTLED: 'The money moved and is not settled yet',
  PAYOUT_CLOSED_BUT_PAID: 'The bank paid after the payout was closed',
  NOT_TRIED: 'No settlement run has reached it yet',
  REFUND_IN_PROGRESS: 'A refund is in progress',
  MERCHANT_BALANCE_NEGATIVE: 'Your refunds after payouts owe more than your next payouts',
}

export function reasonText(code: string) {
  return reasons[code] ?? code
}
