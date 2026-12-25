# 運用担当者向けマニュアル

## operator-access | `Not open to you` と表示されるのはなぜですか？

スタッフアカウントでログインします。Settlement は画面ごとにロールとグループの両方を確認します。`Merchant reconciliation` と `Refunds` は finance、merchant operations、risk のいずれかに属する settlement operator 以上が対象です。`Webhook deliveries` は merchant operations の settlement operator 以上が対象です。多くの操作ボタンには settlement manager が必要です。アクセス管理担当者に割り当てを確認してください。HTTP 403 `FORBIDDEN` の場合は、再試行前に必要なロールとトークンの対象サービスを確認します。

参照 · [views.ts](../../../frontend/apps/settlement/src/views.ts) · [permissions.ts](../../../frontend/apps/settlement/src/permissions.ts) · [errors.md](../../../docs/errors.md)

## operator-members | Admin で会員を検索するには？

`Members` を開き、`Name or member ID` に氏名または会員 ID を入力して `Search` を選びます。該当する会員を開くと、ウォレット、銀行口座、履歴を確認できます。問い合わせ対応や操作の前に会員 ID を照合してください。Admin と Operator は会員情報を編集でき、Viewer は閲覧できます。

参照 · [Members.tsx](../../../frontend/apps/admin/src/screens/Members.tsx) · [permissions.ts](../../../frontend/apps/admin/src/permissions.ts)

## operator-wallet-unknown | `refundSafety UNKNOWN` や `REFUND_NOT_SETTLED` の場合はどうしますか？

リクエスト ID でチャージを開き、銀行と台帳の根拠を確認します。Admin の `Reviews` → `Top-ups` は `GET /money/reviews` の money-service キューを表示します。wallet-service が管理するチャージは運用手順に沿って `GET /wallet/reviews/{requestId}` で確認します。`refundSafety` が `UNKNOWN` の場合は、Admin の該当行で `Ask the bank again` を使うか、wallet-service の場合は運用手順の再照会を行います。銀行が確定結果を返すまで返金済みと入金済みの確定を保留します。HTTP 409 `REFUND_NOT_SETTLED` では状態は変わりません。

参照 · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [Reviews.tsx](../../../frontend/apps/admin/src/screens/Reviews.tsx) · [review.ts](../../../frontend/apps/admin/src/api/review.ts) · [errors.md](../../../docs/errors.md)

## operator-wallet-conflict | `REFUND_EVIDENCE_CONFLICTS` にはどう対応しますか？

同じチャージの返金について、銀行から完了と拒否の両方が報告されています。wallet-service の詳細には `refundSafety CONFLICT`、money-service の記録には `The bank said that the refund finished and that it was refused` が表示される場合があります。レビューを保留し、記録された根拠を残します。銀行の回答と台帳を照合し、インシデント対応手順に沿って報告してください。この状態を強制確定するエンドポイントはありません。

参照 · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [errors.md](../../../docs/errors.md)

## operator-wallet-pending | `REVIEW_ACTION_NOT_FINISHED` になるのはなぜですか？

同じチャージに対する別の操作がまだ完了していません。現在のレビューを取得し、すでに進行中の操作を特定します。wallet-service で操作のリースが切れている場合は、記録された操作を再実行し、確定操作であれば同じ確定結果を指定します。承認に基づく操作は、ワーカーが再試行する運用手順に従ってください。元の操作を安全に完了できるよう保留中の記録を残します。

参照 · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [errors.md](../../../docs/errors.md)

## operator-refunds | 承認待ちやウォレット未登録の返金はどこで確認できますか？

Settlement の `Refunds` を開きます。画面は状態を指定して `GET /settlement/refunds` を呼びます。`Waiting for the ledger` は `REQUESTED`、`The payer has no wallet to receive it` は `NO_WALLET_TO_RECEIVE` です。どちらも `Ask the ledger again` または `Close without a refund` が表示される場合があります。受取ウォレットがない場合は参照情報が必須です。`Over the limit of a day of the merchant` は `AWAITING_APPROVAL` で、返金の承認または拒否を選べます。判断前に権限と根拠を確認します。

参照 · [Refunds.tsx](../../../frontend/apps/settlement/src/screens/Refunds.tsx) · [refund.ts](../../../frontend/apps/settlement/src/api/refund.ts)

## operator-payouts | 出金に `The bank still has not answered.` と表示されたら？

`Payouts` で出金、元の決済、`Payment status` をあわせて確認します。このメッセージは `UNCONFIRMED` の表示です。権限があり操作が表示されていれば、`Ask the bank again` で `POST /settlement/payouts/{payoutId}/ask-again` に再照会を送ります。銀行の根拠で確定するまでは未確認として扱います。新規試行を検討するときは、現在の状態で利用できる操作を確認します。銀行の回答なしで終了した場合、新規試行は銀行が未払いと確認するまで保留されます。

参照 · [Payouts.tsx](../../../frontend/apps/settlement/src/screens/Payouts.tsx) · [payout.ts](../../../frontend/apps/settlement/src/api/payout.ts)

## operator-reconciliation | `MERCHANT_NOT_RECONCILED` と表示される理由は？

Settlement の `Merchant reconciliation` を開きます。画面は `GET /settlement/merchant-reconciliation` を呼びます。加盟店の `Equation`、`Expected`、`Found`、`In flight`、`Holds payouts` を比較してください。加盟店の未解消の差異はその加盟店の出金を保留します。加盟店を特定しない手数料の差異は出金を保留しません。権限のあるマネージャーが根拠を添えて `Reconcile again` を選ぶと再照合が行われます。`LEDGER_NOT_READ` は新しい照合が完了していないことを示します。

参照 · [merchant-reconciliation.md](../../../docs/runbooks/merchant-reconciliation.md)

## operator-schedule | `Reconciliation schedule` は誰が変更できますか？

finance の settlement viewer 以上は画面を開き、`Every`、`Last reconciled`、`Next by`、`Changes of the schedule` を確認できます。finance の settlement manager は根拠を添えて変更できます。間隔には 60〜86400 の整数秒を指定します。HTTP 400 `RECONCILE_EVERY_OUT_OF_RANGE` の場合は入力を修正してください。HTTP 409 `RECONCILE_EVERY_UNCHANGED` は同じ間隔がすでに有効であることを示します。

参照 · [ReconciliationSchedule.tsx](../../../frontend/apps/settlement/src/screens/ReconciliationSchedule.tsx) · [merchant-reconciliation.md](../../../docs/runbooks/merchant-reconciliation.md) · [errors.md](../../../docs/errors.md)

## operator-payout-stop | 出金制御を読み取れない場合、停止状態はどう確認しますか？

Settlement の `Payout stop` で現在の制御状態と各ブロックの対象範囲を確認します。画面に `The payout control was not read, so this block cannot be lifted yet.` と表示される場合があります。`PAYOUT_CONTROL_NOT_READ` の場合は処置を決める前に最新の制御状態を取得します。解除時の根拠が古い場合は再取得し、運用手順に従ってください。スタッフが設定したブロックと台帳のブロックでは解除条件が異なります。

参照 · [payout-stop.md](../../../docs/runbooks/payout-stop.md) · [PayoutStop.tsx](../../../frontend/apps/settlement/src/screens/PayoutStop.tsx) · [errors.md](../../../docs/errors.md)

## operator-approvals | `Cancel the request` だけが表示されるのはなぜですか？

Settlement の `Approvals` では、操作権限のある申請者は自身の申請に対して `Cancel the request` を選べます。要件を満たす別のスタッフには `Approve` と `Refuse` が表示されます。`SECOND_PERSON_AND_ADMIN` が必要な申請では、操作権限のあるスタッフに `Approve as admin` も表示されます。`Needs`、`Status`、`Approved by` を確認し、判断を記録するときは理由を入力します。操作後は承認状態と元の取引状態を確認してください。

参照 · [Approvals.tsx](../../../frontend/apps/settlement/src/screens/Approvals.tsx) · [approval-by-amount.md](../../../docs/runbooks/approval-by-amount.md)

## operator-webhooks | 失敗した Webhook 配信はどこで確認できますか？

Settlement の `Webhook deliveries` で `Merchant`、`Endpoint`、`Attempts`、`Last answer`、`Failed at` を確認します。加盟店とエンドポイントを確認したうえで、操作権限があれば理由を記録し、既存の配信に対して `Send again` を選びます。`POST /settlement/webhook-deliveries/{deliveryId}/resend` が呼び出されます。再送の対象は通知です。決済状態は決済記録で確認します。

参照 · [WebhookDeliveries.tsx](../../../frontend/apps/settlement/src/screens/WebhookDeliveries.tsx) · [webhook.ts](../../../frontend/apps/settlement/src/api/webhook.ts)
