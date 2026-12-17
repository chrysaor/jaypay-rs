const statusText: Record<string, string> = {
  REQUESTED: 'In progress',
  AWAITING_APPROVAL: 'Waits for JayPay to approve it',
  SUCCEEDED: 'Refunded',
  REFUSED: 'Refused',
  NO_WALLET_TO_RECEIVE: 'Waits for the customer wallet',
}

export function refundStatusText(status: string) {
  return statusText[status] ?? status
}
