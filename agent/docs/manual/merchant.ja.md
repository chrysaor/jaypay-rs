# JayPay 加盟店マニュアル

## merchant-get-started | 店舗で JayPay 決済を始めるには？

JayPay の担当者が加盟店用の法人アカウントを用意します。JayPay サイトでそのアカウントにサインインし、**Merchant** を開いてください。開発者サイトの **Take a payment** で連携手順を確認できます。**Your keys and payments** からはサインインが必要な加盟店コンソールの **API keys**、**Payments**、**Refunds**、**Webhooks**、**Statement** を開けます。デモショップの **Pay with JayPay** で決済画面への遷移を確認できます。ショップのサーバーから連携を始めるには `CHECKOUT` スコープ付きのキーを用意してください。 [開発者向けガイド](../../../frontend/apps/developers/src/pages/Start.tsx) · [コンソールへのリンク](../../../frontend/apps/developers/src/pages/Account.tsx) · [デモショップ](../../../frontend/apps/shop/src/screens/Shop.tsx)

## merchant-api-key | チェックアウト API キーで 401 または 403 が返るのはなぜ？

`/merchant/api-keys` の **API keys** で `CHECKOUT` スコープ付きのキーを作成します。表示されたキーをショップのサーバー環境に保存してください。以後の一覧ではプレフィックスやキー ID などを確認できます。サーバーから `Authorization: Bearer` ヘッダーで送信します。401 `INVALID_API_KEY` は未登録または失効済みのキーで発生します。403 `API_KEY_SCOPE_MISSING` は必要なスコープがない場合です。計画的に交換する場合は新しいキーを発行してデプロイし、チェックアウトを確認してから古いキーを失効させます。漏えいの疑いがある場合はすぐに失効させてください。キーはブラウザー用のファイルやソース、ログに含めないでください。外部向け加盟店ゲートウェイはチェックアウトセッションの2ルートを公開しています。返金や Webhook の管理はサインイン後のコンソールで行います。 [API キーガイド](../../../frontend/apps/developers/src/pages/ApiKeys.tsx) · [ゲートウェイのルート](../../../deploy/charts/gateway/values.yaml) · [エラー一覧](../../../docs/errors.md)

## merchant-open-session | チェックアウトセッションを作り、購入者を JayPay に案内するには？

ショップのサーバーで商品価格から注文金額を計算し、`orderId`、`amount`、`orderName`、`returnUrl` を指定して `POST /checkout/sessions` を呼び出します。金額は1から10,000,000ウォンの整数です。注文 ID は1〜64文字の英数字、ハイフン、アンダースコアです。返された `sessionId` を注文に保存してから、購入者を JayPay サイトの `/checkout/{sessionId}` に案内します。購入者は JayPay でサインインして支払いを承認します。400 `INVALID_RETURN_URL` の場合はショップの戻り先を確認してください。通常は `https` を使用し、`http://localhost` と `http://127.0.0.1` はローカル開発で使用します。 [セッション仕様](../../../frontend/apps/developers/src/reference.ts) · [API 契約](../../../docs/api-contract.md) · [エラー一覧](../../../docs/errors.md)

## merchant-checkout-retry | ORDER_ID_REUSED、タイムアウト、429 への対応は？

最初のリクエストを保存してください。通信障害やサーバーエラーで成否が不明なときは、同じ `orderId`、`amount`、`orderName`、`returnUrl` で再試行します。409 `ORDER_ID_REUSED` は、同じ注文 ID のセッションに異なる値が登録済みであることを示します。エラーメッセージは “This orderId already has a checkout session with another amount, orderName or returnUrl.” です。元の注文を確認し、決済の成否が不明なときは同じセッションを照会してから次の注文を検討します。外部向け加盟店ゲートウェイでは1アドレスあたり毎分120リクエストが上限です。429 の後は時間をおいて再試行します。処理は HTTP ステータスと JSON の `error` で分岐し、`message` は表示用に使います。診断ログに認証ヘッダーを記録しないでください。 [エラー一覧](../../../docs/errors.md) · [開発者サイトのエラー画面](../../../frontend/apps/developers/src/pages/Errors.tsx) · [ゲートウェイの上限](../../../deploy/charts/gateway/values.yaml)

## merchant-confirm-payment | 戻り先 URL に着いたら支払い完了ですか？

JayPay は `returnUrl` に `sessionId` を追加して購入者を戻します。戻ってきた ID と注文に保存したセッション ID を照合し、サーバーでキーを使って `GET /checkout/sessions/{sessionId}` を照会してください。セッションが一致し、`status` が `PAID` で、注文 ID と金額も一致したときに注文を履行します。`OPEN` は承認待ちです。`FAILED` と `EXPIRED` は終了状態です。未承認のセッションは15分で期限切れになります。購入者が戻らない場合は後で同じセッションを照会します。現在の Webhook は返金を通知します。チェックアウトの完了はセッションの照会で確認します。`paymentStatus=SETTLED` は加盟店への入金を示し、セッションの `status=PAID` とは別の状態です。 [SDK ガイド](../../../frontend/packages/checkout/README.md) · [API 契約](../../../docs/api-contract.md)

## merchant-demo-return | デモショップに “We do not know yet whether the order is paid” と表示されたら？

戻り画面の **Ask again** で、同じ注文とセッションを再確認します。`PAYMENT_NOT_CONFIRMED` は 503 です。この応答だけでは注文の結果は分かりません。ショップのメッセージは “JayPay did not say whether the order is paid. Ask again.” です。`Retry-After` がある場合は従ってください。“Nothing to confirm” は戻り先に利用できる注文情報かセッション情報がありません。元の注文を確認してください。**Pay again** は別の注文を作成します。「The order is not paid」（`PENDING`）でも表示されます。元の注文を確認し、セッションが `OPEN` の間や結果が不明な間は再決済しないでください。`FAILED` または `EXPIRED` を確認してから再注文します。“Order complete” と **See your orders** は支払い確認後に表示されます。 [戻り画面](../../../frontend/apps/shop/src/screens/Return.tsx) · [ショップサーバーのメッセージ](../../../backend/services/shop-server/src/adapter/web.rs) · [エラー一覧](../../../docs/errors.md)

## merchant-sdk | @jaypay/checkout をサーバーとブラウザーでどう使い分ける？

Node 24 以降のサーバーで `@jaypay/checkout/server` から `createSession`、`findSession`、`paidFor`、`webhookIsGenuine` を使います。`paidFor` は `PAID`、注文 ID、金額をチェックします。セッションを照会する前に、戻ってきた ID を保存済みの ID と照合してください。ブラウザーでは `@jaypay/checkout` の `checkoutUrl`、`redirectToCheckout`、`returnedSessionId` を使います。SDK と使用例はフロントエンドのワークスペースにあり、パッケージは現在未公開です。`UNREACHABLE` は10秒以内に応答がなかったか接続できなかったことを示します。セッション作成の成否が不明なら同じリクエストで再試行します。`INVALID_RESPONSE` の場合はサービスの応答と保存済みの注文を確認してから履行します。 [SDK ガイドと使用例](../../../frontend/packages/checkout/README.md)

## merchant-find-payment | 支払いを探し、手数料や入金を照合するには？

**Payments** で **First day** と **Last day** を入力し、**Show** を選ぶと期間内の明細を確認できます。チェックアウトの注文 ID が分かるときは **Order id** に入力し、**Find** を選びます。注文 ID 検索はすべての期間を対象にします。チェックアウトを経由しない直接支払いにはチェックアウトの注文 ID がありません。支払い ID を貼り付けて **Open the payment** を選ぶと詳細を確認できます。**Statement** の **Download CSV** では、最長31日間の売上、手数料、返金を取得できます。売上は依頼時点、返金は成功時点の日付です。支払い詳細を注文と CSV に照らして確認してください。 [支払い画面](../../../frontend/apps/web/src/merchant/Payments.tsx) · [支払い詳細](../../../frontend/apps/web/src/merchant/PaymentDetail.tsx) · [明細画面](../../../frontend/apps/web/src/merchant/StatementScreen.tsx)

## merchant-request-refund | 返金を依頼し、進み具合を確認するには？

**Refunds** の **Refund settings** を確認します。**Ask for a refund** に支払い ID、ウォン単位の金額、理由、必要に応じて記録用のメモを入力し、**Ask for the refund** を選びます。“No payment of yours has this id.” と表示されたら **Payments** で加盟店の支払い ID を確認してください。コンソールは `POST /payments/{paymentId}/refunds` を使用します。同じ画面で失敗後に同じ内容を再送すると、同じ冪等性キーを使います。処理結果が不明な場合は、新しい依頼を送信する前に返金記録を確認します。日次上限を超えると `AWAITING_APPROVAL` になる場合があります。**Refunds** の一覧で進捗を追い、`SUCCEEDED` で返金完了を確認してください。 [返金画面](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [コンソールの API クライアント](../../../frontend/apps/web/src/api/merchant.ts) · [API 契約](../../../docs/api-contract.md)

## merchant-refund-states | 返金が AWAITING_APPROVAL や REFUSED になるのはなぜ？

**Refunds** で状態を読み取ります。`REQUESTED` は依頼の受付、`AWAITING_APPROVAL` は JayPay の担当者による承認待ちです。承認が必要な理由として API が `DAILY_AMOUNT_LIMIT` または `DAILY_COUNT_LIMIT` を返す場合があります。`REFUSED` では `REFUND_WINDOW_EXPIRED`、`REFUNDS_DISABLED`、`REFUNDABLE_AMOUNT_CHANGED` などの拒否理由を確認します。再度依頼する前に理由と支払い詳細を確認してください。`NO_WALLET_TO_RECEIVE` は購入者のウォレットへ返金できていない状態です。支払い ID と返金 ID を添えて JayPay に問い合わせてください。`SUCCEEDED` が完了です。 [返金画面](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [返金 API 契約](../../../docs/api-contract.md) · [返金の状態](../../../docs/flow-states.md)

## merchant-webhook-setup | 返金 Webhook を安全に受け取るには？

**Webhooks** の **Add a webhook endpoint** で公開 `https` の受信先を登録します。表示された署名用シークレットをサーバーに保存します。署名付き JSON POST の種類は `refund.created`、`refund.awaiting_approval`、`refund.succeeded`、`refund.refused` です。JSON を解析する前に、受信したままの本文と `JayPay-Signature` を SDK の `webhookIsGenuine` に渡してください。SDK は署名時刻が現在時刻から5分以内であることを確認します。シークレットの更新後24時間は新旧両方の署名が届きます。この間に受信サーバーを新しいシークレットへ切り替えます。 [Webhook ガイド](../../../frontend/apps/developers/src/pages/Webhooks.tsx) · [SDK ガイド](../../../frontend/packages/checkout/README.md) · [Webhook 画面](../../../frontend/apps/web/src/merchant/Webhooks.tsx)

## merchant-webhook-retry | Webhook の重複、順序の逆転、配信失敗にはどう対応する？

処理済みの `JayPay-Event-Id` を永続的に記録し、同時配信や再起動があっても同じ処理が二重に適用されないようにします。正常に処理したイベントと処理済みのイベントには 2xx を返します。配信順が前後したときは現在の返金記録を確認してください。JayPay は応答を10秒待ち、タイムアウトや 2xx 以外の応答では30秒後に再試行します。間隔は最長1時間まで倍増し、12回目の失敗で自動再試行が終了します。**Webhooks** の **Deliveries** で配信状況を確認し、受信側の問題を解消して再送できます。 [Webhook ガイド](../../../frontend/apps/developers/src/pages/Webhooks.tsx) · [Webhook 画面](../../../frontend/apps/web/src/merchant/Webhooks.tsx)
