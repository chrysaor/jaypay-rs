import { findPaymentById, findPaymentByPublicId, type Received } from '../api/merchant'

export function findPayment(merchantId: string, id: string): Promise<Received | null> {
  return /^[0-9]+$/.test(id) ? findPaymentById(merchantId, Number(id)) : findPaymentByPublicId(merchantId, id)
}

export function paymentPath(payment: { paymentId: number; publicId?: string | null }) {
  return `/merchant/payments/${payment.publicId ?? String(payment.paymentId)}`
}
