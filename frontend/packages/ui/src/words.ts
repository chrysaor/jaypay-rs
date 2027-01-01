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

export const topUpRefusalAdvice = {
  NO_SUCH_ACCOUNT: 'Your bank does not know this account. Link another account on the Bank account page.',
  ACCOUNT_SUSPENDED: 'Your bank has suspended this account. Link another account on the Bank account page.',
  LIMIT_EXCEEDED: 'This is over the limit of your bank account. Add a smaller amount, or try again later.',
  HOLDER_MISMATCH: 'Your bank says someone else holds this account. Link an account in your own name on the Bank account page.',
  COMPANY_ACCOUNT: 'This account belongs to JayPay. Link your own account on the Bank account page.',
  BANK_ERROR: 'Your bank had a problem. Try again later.',
  OTHER: 'Your bank gave a reason we cannot name. Try again later, or link another account on the Bank account page.',
} as const satisfies Words

const topUpRefusedWithoutACode = 'We have no reason from your bank. Try again later, or link another account on the Bank account page.'

export function topUpRefusalAdviceOf(code: string | null | undefined) {
  if (code === null || code === undefined) return topUpRefusedWithoutACode
  return (topUpRefusalAdvice as Words)[code] ?? topUpRefusalAdvice.OTHER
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
  REFUND_EVIDENCE_REQUIRED: 'A refund past the window or the count of refunds of a payment needs a reference to its evidence',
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

export const evidenceReasonCodes = {
  SYSTEM_FAULT: 'System fault',
  CONFIRMED_WITH_THE_OTHER_SIDE: 'Confirmed with the other side',
  CUSTOMER_REQUEST: 'Customer request',
  OTHER: 'Other',
} as const

export type EvidenceReasonCode = keyof typeof evidenceReasonCodes

export const unpaidReasons: Words = {
  PAYOUT_QUOTED_OUTSIDE_THE_BATCHES: 'Another release started the payout and no batch takes it',
  MERCHANT_SWITCHED_OFF: 'The merchant is switched off or was not admitted',
  LEDGER_REFUSED: 'The ledger refused to record the payout',
  PAYMENT_DEBIT_NOT_IN_LEDGER: 'The ledger holds no debit of the payment',
  PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT: 'The ledger holds the debit of the payment for another merchant',
  PAYMENT_DEBIT_OF_ANOTHER_AMOUNT: 'The ledger holds the debit of the payment with another amount',
  PAYMENT_DEBIT_OF_ANOTHER_FEE: 'The ledger holds the debit of the payment with another fee',
  ENTRY_NOT_POSTABLE: 'The ledger cannot post the entry of the payout until its defect is fixed',
  PAYOUT_UNCONFIRMED: 'Payout confirmation pending',
  PAYOUT_NOT_SENT: 'The bank never received the payout, and its payments join the batch of the next payout day',
  PAYOUT_REFUSED: 'The bank refused the payout',
  NOT_TRIED: 'No settlement run has tried it',
  MERCHANT_PAYOUTS_STOPPED: 'A settlement manager stopped the payouts of the merchant',
  MERCHANT_NOT_RECONCILED: 'The payments of the merchant do not reconcile with the ledger',
  REFUND_IN_PROGRESS: 'A refund of the payment is open, or the payment is refunded in full',
  MERCHANT_BALANCE_NEGATIVE: 'The merchant owes more for refunds than it is owed',
}

export const merchantUnpaidReasons: Words = {
  PAYOUT_QUOTED_OUTSIDE_THE_BATCHES: 'Our team checks the payout before it is paid',
  MERCHANT_SWITCHED_OFF: 'Your merchant is switched off or was not admitted',
  MERCHANT_PAYOUTS_STOPPED: 'Your payouts are stopped while our team checks them',
  MERCHANT_NOT_RECONCILED: 'Your payments are still being checked',
  LEDGER_REFUSED: 'Our team checks the payout before it is paid',
  PAYMENT_DEBIT_NOT_IN_LEDGER: 'Our team checks the payment before it is paid out',
  PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT: 'Our team checks the payment before it is paid out',
  PAYMENT_DEBIT_OF_ANOTHER_AMOUNT: 'Our team checks the payment before it is paid out',
  PAYMENT_DEBIT_OF_ANOTHER_FEE: 'Our team checks the payment before it is paid out',
  ENTRY_NOT_POSTABLE: 'Our team checks the payout and pays it again',
  PAYOUT_UNCONFIRMED: 'Payout confirmation pending',
  PAYOUT_NOT_SENT: 'The payout was not sent and is sent again',
  PAYOUT_REFUSED: 'The bank refused the payout',
  NOT_TRIED: 'No settlement run has reached it yet',
  REFUND_IN_PROGRESS: 'A refund is in progress',
  MERCHANT_BALANCE_NEGATIVE: 'Your refunds after payouts owe more than your next payouts',
}

export const payoutStopCauses: Words = {
  EVIDENCE_GAP: 'The record of the ledger reads has a gap',
  LEDGER_DOES_NOT_RECONCILE: 'The ledger does not reconcile',
  PAYMENT_CHECK: 'A payout differs from the ledger',
  STAFF: 'Stopped by a person',
  UNKNOWN: 'A cause this release does not know',
}

export const payoutWaits: Words = {
  PAYOUTS_NOT_RECORDED: 'Some payouts got no answer from the ledger',
  HOLIDAYS_NOT_LISTED: 'The bank holidays of this year are not listed',
  ACCOUNT_NOT_REGISTERED: 'The merchant has no payout account',
  ACCOUNT_NOT_ANSWERED: 'The bank account of the merchant could not be read',
  LEDGER_NOT_ANSWERED: 'The ledger did not answer about the batch',
  BALANCE_NEGATIVE: 'The merchant owes more than it earned',
  BLOCKED: 'A stop of the payouts is in force',
  OPEN_BATCH: 'The bank has not proven how the earlier batch ended',
  BATCH_BEING_MADE: 'The batch of this merchant is being made',
  DRAFT_STOPPED: 'The making of the batch stopped',
  HELD_BY_EVIDENCE: 'An earlier batch of this merchant is held',
  LAST_BATCH_UNFINISHED: 'The payments of the earlier batch are still being written',
  OF_ANOTHER_INCARNATION: 'The earlier batch is from before the ledger was restored',
  TOO_MANY_PAYMENTS: 'The merchant has more payments than one batch may hold',
  NEW_ACCOUNT_NEEDED: 'The merchant has to change its payout account',
  RETURN_NOT_ON_THE_STATEMENT: 'No bank statement shows yet that the money came back',
  OWES_MORE: 'The merchant owes more than would be sent',
  LIMIT_NOT_APPROVED: 'No largest amount of a batch is approved',
  OVER_THE_MAXIMUM: 'The amount is over the largest that one batch may send',
}
