# 운영자 매뉴얼

## operator-access | `Not open to you`가 표시되는 이유는 무엇인가요?

직원 계정으로 로그인합니다. Settlement는 화면마다 역할과 그룹을 확인합니다. `Merchant reconciliation`과 `Refunds`는 finance, merchant operations, risk 중 한 그룹의 settlement operator 이상이 볼 수 있습니다. `Webhook deliveries`는 merchant operations의 settlement operator 이상이 볼 수 있습니다. 대부분의 조치 버튼은 settlement manager에게 표시됩니다. 권한 담당자에게 역할과 그룹을 확인해 달라고 요청하세요. HTTP 403 `FORBIDDEN`이 나오면 재시도 전에 필요한 역할과 토큰의 대상 서비스를 확인합니다.

근거 · [views.ts](../../../frontend/apps/settlement/src/views.ts) · [permissions.ts](../../../frontend/apps/settlement/src/permissions.ts) · [errors.md](../../../docs/errors.md)

## operator-members | Admin에서 회원을 어떻게 찾나요?

`Members`를 열고 `Name or member ID`에 이름이나 회원 ID를 입력해 `Search`를 누릅니다. 일치하는 회원을 열어 지갑, 은행 계좌, 이력을 확인합니다. 고객 응대나 조치 전에 회원 ID부터 대조하세요. Admin과 Operator는 회원 정보를 수정할 수 있으며 Viewer는 조회할 수 있습니다.

근거 · [Members.tsx](../../../frontend/apps/admin/src/screens/Members.tsx) · [permissions.ts](../../../frontend/apps/admin/src/permissions.ts)

## operator-wallet-unknown | `refundSafety UNKNOWN`이나 `REFUND_NOT_SETTLED`가 나오면 어떻게 하나요?

요청 ID로 충전을 조회하고 은행과 원장 근거를 확인합니다. Admin의 `Reviews` → `Top-ups`는 `GET /money/reviews`를 통해 money-service 대기열을 보여 줍니다. wallet-service가 맡은 충전은 운영 절차에 따라 `GET /wallet/reviews/{requestId}`로 확인합니다. `refundSafety`가 `UNKNOWN`이면 Admin의 해당 행에서 `Ask the bank again`을 선택하거나, wallet-service 건이면 운영 절차의 재조회 경로를 사용합니다. 은행이 최종 결과를 줄 때까지 환불 및 충전 확정을 모두 보류합니다. HTTP 409 `REFUND_NOT_SETTLED`는 상태가 바뀌지 않았다는 뜻입니다.

근거 · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [Reviews.tsx](../../../frontend/apps/admin/src/screens/Reviews.tsx) · [review.ts](../../../frontend/apps/admin/src/api/review.ts) · [errors.md](../../../docs/errors.md)

## operator-wallet-conflict | `REFUND_EVIDENCE_CONFLICTS`는 어떻게 처리하나요?

같은 충전 환불에 대해 은행이 완료와 거절을 모두 회신한 상태입니다. wallet-service 상세에는 `refundSafety CONFLICT`, money-service의 기록에는 `The bank said that the refund finished and that it was refused`가 표시될 수 있습니다. 검토를 보류하고 기록된 증거를 보존하세요. 은행 회신과 원장을 대조해 장애 대응 절차로 전달합니다. 이 충돌을 강제로 확정하는 엔드포인트는 없습니다.

근거 · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [errors.md](../../../docs/errors.md)

## operator-wallet-pending | `REVIEW_ACTION_NOT_FINISHED`는 무엇을 막나요?

같은 충전 건에서 다른 조치가 아직 끝나지 않았습니다. 현재 검토 기록을 읽어 먼저 진행 중인 조치를 식별합니다. wallet-service 검토에서 조치의 임대가 만료됐다면 기록된 같은 조치를 재시도하고, 확정 조치라면 결과도 동일하게 지정합니다. 승인으로 시작된 조치는 작업자가 자동 재시도하는 운영 절차를 따릅니다. 먼저 시작된 조치가 안전하게 끝나도록 대기 기록을 보존하세요.

근거 · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [errors.md](../../../docs/errors.md)

## operator-refunds | 승인 대기나 수취 지갑이 없는 환불은 어디서 보나요?

Settlement의 `Refunds`를 엽니다. 목록은 상태별로 `GET /settlement/refunds`를 조회합니다. `Waiting for the ledger`는 `REQUESTED`, `The payer has no wallet to receive it`는 `NO_WALLET_TO_RECEIVE`입니다. 두 상태 모두 `Ask the ledger again`이나 `Close without a refund`가 표시될 수 있습니다. 수취 지갑이 없는 건에는 근거 참조가 필요합니다. `Over the limit of a day of the merchant`는 `AWAITING_APPROVAL`이며 환불을 승인하거나 거절할 수 있습니다. 결정 전에 권한과 근거를 확인하세요.

근거 · [Refunds.tsx](../../../frontend/apps/settlement/src/screens/Refunds.tsx) · [refund.ts](../../../frontend/apps/settlement/src/api/refund.ts)

## operator-payouts | 지급에 `The bank still has not answered.`가 뜨면 어떻게 하나요?

`Payouts`에서 지급 건, 원래 결제 및 `Payment status`를 함께 확인합니다. 이 문구는 `UNCONFIRMED`일 때 표시됩니다. 권한이 있고 버튼이 표시되면 `Ask the bank again`으로 `POST /settlement/payouts/{payoutId}/ask-again`에 조회를 보냅니다. 은행 근거가 확정될 때까지 미확인으로 처리합니다. 새 시도를 검토할 때는 현재 상태에서 제공되는 조치부터 확인하세요. 은행 답변 없이 종료된 지급은 은행이 미지급을 확인할 때까지 새 시도가 보류됩니다.

근거 · [Payouts.tsx](../../../frontend/apps/settlement/src/screens/Payouts.tsx) · [payout.ts](../../../frontend/apps/settlement/src/api/payout.ts)

## operator-reconciliation | 결제에 `MERCHANT_NOT_RECONCILED`가 표시되는 이유는 무엇인가요?

Settlement의 `Merchant reconciliation`을 엽니다. 화면은 `GET /settlement/merchant-reconciliation`을 조회합니다. 해당 가맹점의 `Equation`, `Expected`, `Found`, `In flight`, `Holds payouts`를 대조하세요. 가맹점의 미해결 불일치는 해당 가맹점의 지급을 보류합니다. 가맹점이 없는 수수료 불일치는 지급을 보류하지 않습니다. 권한이 있는 관리자가 근거와 함께 `Reconcile again`을 선택하면 서버가 다시 대사합니다. `LEDGER_NOT_READ`는 새 대사가 완료되지 않았다는 뜻입니다.

근거 · [merchant-reconciliation.md](../../../docs/runbooks/merchant-reconciliation.md)

## operator-schedule | 누가 `Reconciliation schedule`을 변경할 수 있나요?

finance 그룹의 settlement viewer 이상은 `Every`, `Last reconciled`, `Next by`, `Changes of the schedule`을 볼 수 있습니다. finance 그룹의 settlement manager는 근거를 첨부해 설정을 바꿀 수 있습니다. 간격은 60~86400 사이의 정수 초로 입력합니다. HTTP 400 `RECONCILE_EVERY_OUT_OF_RANGE`가 나오면 간격을 수정하세요. HTTP 409 `RECONCILE_EVERY_UNCHANGED`는 이미 같은 간격이 적용 중이라는 뜻입니다.

근거 · [ReconciliationSchedule.tsx](../../../frontend/apps/settlement/src/screens/ReconciliationSchedule.tsx) · [merchant-reconciliation.md](../../../docs/runbooks/merchant-reconciliation.md) · [errors.md](../../../docs/errors.md)

## operator-payout-stop | 지급 제어 정보를 읽을 수 없을 때 중지 상태는 어떻게 확인하나요?

Settlement의 `Payout stop`에서 현재 제어 상태와 활성 차단의 적용 범위를 확인합니다. `The payout control was not read, so this block cannot be lifted yet.`가 표시될 수 있습니다. `PAYOUT_CONTROL_NOT_READ`가 나오면 판단 전에 현재 제어 상태를 다시 조회합니다. 해제에 사용한 근거가 오래됐다면 최신 상태를 받고 운영 절차를 따르세요. 직원 차단과 원장 차단은 해제 요건이 다릅니다.

근거 · [payout-stop.md](../../../docs/runbooks/payout-stop.md) · [PayoutStop.tsx](../../../frontend/apps/settlement/src/screens/PayoutStop.tsx) · [errors.md](../../../docs/errors.md)

## operator-approvals | `Cancel the request`만 표시되는 이유는 무엇인가요?

Settlement의 `Approvals`에서 조치 권한이 있는 요청자는 자신의 요청에 대해 `Cancel the request`를 사용할 수 있습니다. 권한 요건을 충족한 다른 직원에게는 `Approve`와 `Refuse`가 표시됩니다. `SECOND_PERSON_AND_ADMIN`이 필요한 요청은 조치 권한이 있는 직원에게 `Approve as admin`도 표시됩니다. `Needs`, `Status`, `Approved by`를 확인하고 결정할 때 이유를 입력합니다. 조치 후 승인 상태와 원래 거래 상태를 각각 확인하세요.

근거 · [Approvals.tsx](../../../frontend/apps/settlement/src/screens/Approvals.tsx) · [approval-by-amount.md](../../../docs/runbooks/approval-by-amount.md)

## operator-webhooks | 실패한 웹훅 전달은 어떻게 확인하나요?

Settlement의 `Webhook deliveries`에서 `Merchant`, `Endpoint`, `Attempts`, `Last answer`, `Failed at`를 확인합니다. 가맹점과 엔드포인트를 확인한 뒤 권한이 있다면 이유를 기록하고 기존 전달 건의 `Send again`을 선택합니다. `POST /settlement/webhook-deliveries/{deliveryId}/resend`가 호출됩니다. 재전송 대상은 알림입니다. 결제 상태는 결제 기록에서 확인하세요.

근거 · [WebhookDeliveries.tsx](../../../frontend/apps/settlement/src/screens/WebhookDeliveries.tsx) · [webhook.ts](../../../frontend/apps/settlement/src/api/webhook.ts)
