import { call, postJson } from "@jaypay/api/client";
import { z } from "zod";
import { approvalSchema } from "./approval";
import type { ReasonCode } from "./remittanceReview";

const unpaidPaymentSchema = z.object({
  paymentId: z.number(),
  requestId: z.string(),
  franchiseId: z.string(),
  amount: z.number(),
  reason: z.string(),
  paidAt: z.string(),
  waitingSeconds: z.number(),
  payoutId: z.number().nullable(),
  payoutStatus: z.string().nullable(),
});

const payoutSchema = z.object({
  payoutId: z.number(),
  requestId: z.string(),
  paymentId: z.number(),
  attempt: z.number(),
  merchantId: z.string(),
  amount: z.number(),
  bankName: z.string(),
  bankAccountNumber: z.string(),
  payoutStatus: z.string(),
  refusalCode: z.string().nullable(),
  refusalMessage: z.string().nullable(),
  paymentStatus: z.string(),
  lastAttempt: z.boolean(),
  requestedAt: z.string(),
  answeredAt: z.string().nullable(),
  acknowledgedAt: z.string().nullable(),
  outcome: z.string().nullable(),
  waitingSeconds: z.number(),
});

const settledAgainSchema = z.object({
  paymentId: z.number(),
  paymentStatus: z.string(),
});

const reconcileScheduleSchema = z.object({
  everySeconds: z.number(),
  changedAt: z.string().nullable(),
  checkedAt: z.string().nullable(),
  dueAt: z.string().nullable(),
});

const reconcileScheduleChangeSchema = z.object({
  everySecondsBefore: z.number(),
  everySecondsAfter: z.number(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  staff: z.string(),
  changedAt: z.string(),
});

const reconcileSchedulePath = "/settlement/merchant-reconciliation/schedule";

export const reconcileEveryLimits = { shortest: 60, longest: 86400 } as const;

export const payoutStatuses = [
  "CLOSED_BUT_PAID",
  "UNCONFIRMED",
  "PROCESSING",
  "NEEDS_REVIEW",
  "REFUSED",
  "PAID_DESPITE_REFUSAL",
  "NOT_SENT",
  "PAID",
  "CLOSED_AS_PAID",
  "CLOSED_AS_NOT_PAID",
] as const;

export const payoutActions = [
  "ask-again",
  "new-attempt",
  "acknowledge",
  "acknowledge-closed-but-paid",
  "close-as-paid",
  "close-as-not-paid",
] as const;

export type PayoutStatus = (typeof payoutStatuses)[number];
export type UnpaidPayment = z.output<typeof unpaidPaymentSchema>;
export type Payout = z.output<typeof payoutSchema>;
export type PayoutAction = (typeof payoutActions)[number];
export type Evidence = {
  reasonCode: ReasonCode;
  reason: string;
  reference: string;
};
export type PayoutAct = Evidence & { payoutId: number; action: PayoutAction };
export type SettleAgain = Evidence & { paymentId: number };
export type ReconcileSchedule = z.output<typeof reconcileScheduleSchema>;
export type ReconcileScheduleChange = z.output<
  typeof reconcileScheduleChangeSchema
>;
export type ReconcileScheduleRequest = Evidence & { everySeconds: number };

function bodyOf({ reasonCode, reason, reference }: Evidence) {
  return reference === ""
    ? { reasonCode, reason }
    : { reasonCode, reason, reference };
}

export function findUnpaidPayments() {
  return call(
    "payment",
    "/settlement/unpaid-payments",
    z.array(unpaidPaymentSchema),
  );
}

export function findPayouts(status: PayoutStatus) {
  return call(
    "payment",
    `/settlement/payouts?status=${status}`,
    z.array(payoutSchema),
  );
}

export function actOnPayout({ payoutId, action, ...evidence }: PayoutAct) {
  return call(
    "payment",
    `/settlement/payouts/${String(payoutId)}/${action}`,
    z.union([payoutSchema, approvalSchema]),
    postJson(bodyOf(evidence)),
  );
}

export function settleAgain({ paymentId, ...evidence }: SettleAgain) {
  return call(
    "payment",
    `/settlement/unpaid-payments/${String(paymentId)}/settle-again`,
    settledAgainSchema,
    postJson(bodyOf(evidence)),
  );
}

export function findReconcileSchedule() {
  return call("payment", reconcileSchedulePath, reconcileScheduleSchema);
}

export function findReconcileScheduleChanges() {
  return call(
    "payment",
    `${reconcileSchedulePath}/changes`,
    z.array(reconcileScheduleChangeSchema),
  );
}

export function changeReconcileSchedule({
  everySeconds,
  ...evidence
}: ReconcileScheduleRequest) {
  const body = { everySeconds, ...bodyOf(evidence) };
  return call("payment", reconcileSchedulePath, reconcileScheduleSchema, {
    ...postJson(body),
    method: "PUT",
  });
}
