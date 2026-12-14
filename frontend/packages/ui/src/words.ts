export type Words = Readonly<Record<string, string>>

export function wordsOf(words: Words, code: string | null | undefined) {
  if (code === null || code === undefined) return ''
  return words[code] ?? code
}

export const refundRefusals: Words = {
  NO_DECREASE: 'The ledger has no debit under this request id',
  DECREASE_NOT_APPLIED: 'The debit of this request did not succeed, so there is nothing to give back',
  ALREADY_REFUNDED: 'Another request already gave this money back',
  REFUNDED_IN_PART: 'Refunds of the payment already took a part of this debit',
  NOT_WAITING_FOR_THE_BANK: 'The debit waits for no bank, so a refund ahead of the bank does not apply',
  NOT_REFUNDABLE: 'The ledger refused the refund without a reason this version reads',
  ENTRY_NOT_POSTABLE: 'The ledger cannot record the refund until its defect is fixed',
}

export const bankAnswers: Words = {
  APPLIED: 'The bank moved the money',
  REFUSED: 'The bank refused and moved nothing',
  REFUSED_BUT_MOVED: 'The bank refused, but the money moved',
  NEVER_RECEIVED: 'The bank never received the request',
  VOIDED: 'The transfer was voided',
  STILL_PROCESSING: 'The bank is still processing the transfer',
  BEING_SENT: 'A send held the transfer while the bank was asked',
  BANK_DID_NOT_ANSWER: 'The bank did not answer',
  NO_TRANSFER: 'There is no bank transfer under this request id',
  BANKING_DID_NOT_ANSWER: 'banking-service did not answer',
}

export const bankRefusals: Words = {
  NO_SUCH_ACCOUNT: 'No such account',
  ACCOUNT_SUSPENDED: 'The account is suspended',
  LIMIT_EXCEEDED: 'Over the limit of the account',
  HOLDER_MISMATCH: 'The holder does not match the account',
  BANK_ERROR: 'An error at the bank',
  OTHER: 'Another reason',
}

export function bankRefusalOf(code: string, message: string | null) {
  const words = wordsOf(bankRefusals, code)
  return message && message !== words ? `${words}. The bank said: ${message}` : words
}

export const refundApprovalReasons: Words = {
  DAILY_AMOUNT_LIMIT: 'Over the amount the merchant may refund in a day',
  DAILY_COUNT_LIMIT: 'Over the number of refunds the merchant may make in a day',
}

export const refundRefusalReasons: Words = {
  PAYMENT_NOT_PAID: 'The payment is not paid',
  PAYOUT_STARTED: 'The payout of the payment has started',
  REFUND_WINDOW_EXPIRED: 'The time to refund this payment has passed',
  REFUND_LIMIT_REACHED: 'The payment has taken as many refunds as it may',
  REFUND_OVER_THE_PAYMENT: 'The refunds would give back more than the payment took',
  REFUNDABLE_AMOUNT_CHANGED: 'What may be refunded changed before the refund was decided',
  PAYMENT_DEBIT_NOT_IN_LEDGER: 'The ledger holds no debit of the payment',
  PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT: 'The debit of the payment paid another merchant',
  PAYMENT_DEBIT_OF_ANOTHER_PAYER: 'The debit of the payment took the money of another member',
  PAYMENT_REFUNDED_OTHERWISE: 'The debit of the payment was given back whole another way',
  LEDGER_REFUSED: 'The ledger refused the refund',
  CLOSED_BY_STAFF: 'A staff member closed the refund',
  REFUNDS_DISABLED: 'Refunds are switched off for the merchant',
  REFUND_EVIDENCE_REQUIRED: 'A refund to a payer without a wallet needs a reference to its evidence',
  REFUSED_BY_APPROVER: 'The approver refused the refund',
}

export const requesterKinds: Words = {
  MERCHANT_KEY: 'The API key of the merchant',
  MEMBER: 'The member',
  STAFF: 'A staff member',
}

export const transferStatuses: Words = {
  PENDING: 'Pending',
  SUCCEEDED: 'Succeeded',
  FAILED: 'Failed',
  CANCELLED: 'Cancelled',
  REFUSED_BUT_MOVED: 'Refused, but the money moved',
}

export const approvalWhys: Words = {
  AMOUNT: 'The amount needs a second person',
  ALONE_LIMIT_REACHED: 'The total done alone today is over the limit',
  ALONE_BOOK_UNANSWERED: 'money-service did not answer what was done alone today',
}

export const entryNotPostedReasons: Words = {
  WITHOUT_A_KEY: 'The entry has no key',
  FEWER_THAN_TWO_LINES: 'The entry has fewer than two lines',
  A_LINE_OF_ZERO: 'A line of the entry is 0',
  A_LINE_OUT_OF_RANGE: 'A line of the entry is out of range',
  AN_ACCOUNT_THAT_IS_NOT_ONE: 'A line names an account that does not exist',
  NOT_BALANCED: 'The lines of the entry do not add up to 0',
  KEY_OF_ANOTHER_ENTRY: 'Another entry of other lines holds its key',
}

export const ledgerDomains: Words = {
  TOP_UP: 'Top-ups',
  PAYMENT: 'Payments',
  REFUND: 'Refunds',
  PAYOUT: 'Payouts',
  REMITTANCE: 'Remittances',
  WITHDRAWAL: 'Withdrawals',
  ADJUSTMENT: 'Adjustments',
  BANK: 'Answers of the bank',
  OTHER: 'Other',
}
