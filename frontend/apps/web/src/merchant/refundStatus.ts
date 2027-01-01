const statusText: Record<string, string> = {
  REQUESTED: 'In progress',
  AWAITING_APPROVAL: 'Waits for JayPay to approve it',
  SUCCEEDED: 'Refunded',
  REFUSED: 'Refused',
}

export function refundStatusText(status: string) {
  return statusText[status] ?? status
}
