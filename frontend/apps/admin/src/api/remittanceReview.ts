import { call, postJson } from "@jaypay/api/client";
import { z } from "zod";

const remittanceReviewSchema = z.object({
  remittanceId: z.string(),
  requestId: z.string(),
  fromMembershipId: z.string(),
  amount: z.number(),
  state: z.string(),
  requestedAt: z.string(),
  ageSeconds: z.number(),
  attempts: z.number(),
  lastError: z.string(),
});

const actedSchema = z.object({
  remittanceId: z.string(),
  remittanceStatus: z.string(),
});

export const reasonCodes = {
  SYSTEM_FAULT: "System fault",
  CONFIRMED_WITH_THE_OTHER_SIDE: "Confirmed with the other side",
  CUSTOMER_REQUEST: "Customer request",
  OTHER: "Other",
};

export type ReasonCode = keyof typeof reasonCodes;
export type RemittanceReview = z.output<typeof remittanceReviewSchema>;
export type RemittanceReviewAction = {
  remittanceId: string;
  action: "retry" | "refund";
  reasonCode: ReasonCode;
  reason: string;
  reference: string;
};

export function findRemittanceReviews() {
  return call(
    "remittance",
    "/remittance/reviews",
    z.array(remittanceReviewSchema),
  );
}

export function actOnRemittanceReview({
  remittanceId,
  action,
  reasonCode,
  reason,
  reference,
}: RemittanceReviewAction) {
  const body =
    reference === ""
      ? { reasonCode, reason }
      : { reasonCode, reason, reference };
  return call(
    "remittance",
    `/remittance/reviews/${encodeURIComponent(remittanceId)}/${action}`,
    actedSchema,
    postJson(body),
  );
}
