# システム

どんなサービスがあり、境界はどこで、リクエストがどう流れるかを扱います。詳細は[システムリファレンス](../../system-reference.md)、[サービスごとの説明](../../services.md)、[フローごとの状態](../../flow-states.md)にあります。

## 現在のアーキテクチャ

```mermaid
flowchart LR
  browser[ブラウザー] --> gateway[ゲートウェイ]
  merchant[加盟店のサーバー] --> gateway
  gateway --> keycloak[Keycloak]
  gateway --> flows[payment, remittance, money]
  flows -->|リクエスト id 付きの HTTP| parties[membership, banking]
  flows -->|イベント| kafka[(Kafka)]
  kafka --> readers[money-query, event-flow]
  flows --> db[(PostgreSQL、サービスごとにデータベース一つ)]
```

現在の姿です。すべての呼び出し、トピック、ストアをコードから描いた図は[システムリファレンス](../../system-reference.md)にあります。

- **入口**: ゲートウェイ(Envoy Gateway)一つが六つのサイトをそれぞれ別のポートで公開し、`/api/<service>/...` をサービスへ渡します。渡す前にトークンとロールを確認します。顧客、スタッフ、パートナーのログインは Keycloak が受け持ちます。
- **サービス**: Rust のサービスが九つ。何も保存しない money-aggregation-service を除き、それぞれ自分の PostgreSQL データベースを使います。

| サービス | 受け持つもの |
| --- | --- |
| membership-service | 会員と Keycloak の会員アカウント |
| banking-service | 登録された銀行口座と銀行へのすべての振込。銀行は代役です |
| money-service | ウォレットと複式簿記の元帳。引き継ぎの前に始めた入金のコードはなく、引退の記録だけが 0.25.0 まで残ります |
| wallet-service | 自分のデータベース上の入金の saga。gateway が顧客の入金をこのサービスに送り、このサービスがその手順を元帳に送り、money-service が始めた入金と合わせて一つの一覧で返します。このサービスの入金のうち人の判断を待つものは、担当者がこのサービスで処理します。[#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| remittance-service | 会員または銀行口座への送金 |
| payment-service | 決済、加盟店、返金、精算と支払い |
| money-aggregation-service | 一つの住所にあるウォレットの合計。リクエスト時に計算します |
| money-query-service | 住所ごとのチャージ合計。イベントを読んで作ります |
| event-flow-service | フローごとのステップ。管理コンソール用です |

- **呼び出し**: お金を動かすフローは他のサービスを HTTP で呼び、何かを変える呼び出しにはリクエスト id が付きます。そのため同じ呼び出しがもう一度来ても何も変わりません。呼び出しの間はトランザクションを開いたままにしません。
- **イベント**: Kafka は起きたことを、自分のテーブルを作る読み手へ届けます。コマンドは運びません。
- **サービスの内部**: `domain` ← `application` ← `adapter`。`domain` は他の二つを取り込まず、`application` は port を通してのみ外とつながります。
- **payment-service の内部**: 決済、加盟店、精算、元帳との照合が、一つのデータベースを共有する四つの境界です。テーブルごとに書き込む境界は一つで、`payment` と `merchant` は列ごとに持ち主がいます。決定 [0334](../../decisions/0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md)。
- **すべてのサービスの上限**: 同時に 64 リクエスト、接続プール 10、ロック待ち 1 秒、文の実行 10 秒。上限を超えたリクエストには 503 と `Retry-After` で答えます。
- **サービスのプロセス**: wallet-service、remittance-service、payment-service は元帳との照合を二つ目のプロセスで動かします。同じイメージを `jobs` コマンドで起動したもので、接続プールは 2、リクエストを受けるポートはありません。別のサービスではありません。サービスのデータベース、マイグレーション、身元を共有し、照合に関するリクエストはすべてサービスが答えます。決定 [0267](../../decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md)。money-service にもこのプロセスがあり、一括送金の決済を元帳に記録します。[0291](../../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)。加盟店に支払うジョブは payment-service の中で動き、場所を一つに決めるまでは設定で二つ目のプロセスに移せます。[0336](../../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md)。ジョブの一つは CronJob が起動します。毎時、money-query-service のイメージの pod が `forget-handled-recharges` を接続 1 本で一度だけ実行して終了し、CronJob のない環境ではサービス自身がそのジョブを起動します。決定 [0268](../../decisions/archive/0.23.0/0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md)。

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| 文書がコードにある呼び出し、トピック、ストアをそのまま述べている | Verified | `make verify` の `docs` ステップが Compose、呼び出しの一覧、コードから図を描き、違えば失敗します |
| 再送されたリクエストはお金を一度だけ動かす | Verified | money-service の `tests/repeated_requests.rs`、remittance-service と payment-service の `tests/first_request.rs`。[テスト](../../testing.md)を参照 |
| 二つの書き込みの間や呼び出しの前後でプロセスが落ちても、フローは本来の結果で終わる | Verified | 四つのサービスの `tests/failpoints.rs`。止める地点は[テスト](../../testing.md)にあります |
| サービスは上限を超える仕事を抱え込まずに断る | Verified | [負荷](../../load.md)の 2026-12-11 の測定: Compose でサービスごとにインスタンス一つ |
| 一つのサービスの複数インスタンスが同時に動く | Implemented | コードの lease、advisory lock、`SKIP LOCKED`、そして worker を並行に動かすテスト。負荷の測定はすべてインスタンス一つで行いました |
| サービス内部の依存の向き | Implemented | これを捕まえる検査はありません。[#506](https://github.com/chrysaor/jaypay-rs/issues/506) で点検します |
| 失敗しているサービスを呼び出し側が呼ぶのをやめる | Planned | [#220](https://github.com/chrysaor/jaypay-rs/issues/220) |
| 支払い停止が、支払いを記録する場所と送る場所で守られる | Verified | money-service が判断します。停止中は新しい支払いを記録せず [`recording.rs`](../../../backend/services/money-service/tests/payout_batches/recording.rs)、一括送金の許可も与えません [`grants.rs`](../../../backend/services/money-service/tests/payout_batches/grants.rs)。停止の前に許可がコミットされた一括送金は出ていくことがあります |
| payment-service が決済、加盟店、精算を一つのサービスに持つ | Partial | 動いていますが大きいです。何を切り出すかは [#483](https://github.com/chrysaor/jaypay-rs/issues/483) で決めます |
| payment-service の境界は自分のテーブルと列にだけ書き込む | Partial | [`architecture.rs`](../../../backend/services/payment-service/tests/architecture.rs) がソースの書き込み文をすべて読み、境界を越える書き込みが新しくできたとき、持ち主のいないテーブルがあるとき、読めない文があるときに失敗します。まだ境界を越える文はそこに挙げてあります。読み取りは分けていません |

## 目標アーキテクチャ

[0087](../../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) で決定しました。元帳が中心です。フローはコマンドの識別子を付けて HTTP で元帳に依頼し、元帳は同じコマンドに同じ結果を答え、記録したものを事実として発行し、独立した読み手がそれを追います。 [開発の目標アーキテクチャ](README.md#開発の目標アーキテクチャ)の中心です。

- money-service は元帳サービスになります。チャージの saga は wallet-service へ移しました。[#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- 元帳に書く道はサービスの記録関数一つだけで、この関数は検査を通った仕訳だけを受け取ります。[#357](https://github.com/chrysaor/jaypay-rs/issues/357)
- hold が、お金を確定または解放する前に別に確保します。[#358](https://github.com/chrysaor/jaypay-rs/issues/358)
- money-service は元帳の支払い記録で一度、送信の許可でもう一度、支払いを許可します。banking-service はその許可があるときだけ送り、銀行が答えなかった支払いは送り直しません。[0172](../../decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md)
- 提案の段階で、決まっていないもの: payment-service から何を切り出すか([#483](https://github.com/chrysaor/jaypay-rs/issues/483))、読み取りサービス二つをレポートサービス一つにまとめるか([#25](https://github.com/chrysaor/jaypay-rs/issues/25))。

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.10.0 | すべてのサービスが Rust のイメージで動き、Axon Server と DynamoDB Local がなくなった | [0015](../../decisions/archive/0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md) |
| 0.10.0 | saga のステップが他のサービスを HTTP で呼ぶ | [0010](../../decisions/archive/0.10.0/0010-saga-steps-call-other-services-over-http.md) |
| 0.14.0 | 加盟店が checkout session と API キーで決済を受ける | [0044](../../decisions/archive/0.14.0/0044-a-merchant-takes-a-payment-through-a-checkout-session.md) |
| 0.15.0 | 精算が専用のサイトで動く | [0075](../../decisions/archive/0.15.0/0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md) |
| 0.16.0 | money-service が元帳になり、仕訳帳が基準になった | [0087](../../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) |
| 0.17.0 | サービスが同時に 64 リクエストだけを処理し、残りを断る | [0125](../../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md) |
| 0.24.0 (unreleased) | payment-service のテーブルごとに書き込む境界が一つに決まった | [0334](../../decisions/0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md) |
| 0.24.0 (unreleased) | 両方の場所を計測するまで、payment-service のどのプロセスが加盟店に支払うかを設定で決める | [0336](../../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md) |

## 次のステップ

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357)、[#358](https://github.com/chrysaor/jaypay-rs/issues/358)、[#359](https://github.com/chrysaor/jaypay-rs/issues/359)、[#360](https://github.com/chrysaor/jaypay-rs/issues/360): 元帳サービスへの各段階。
- [#275](https://github.com/chrysaor/jaypay-rs/issues/275): 決済、送金、銀行振込もチャージの saga と同じライブラリの上で動きます。
- [#220](https://github.com/chrysaor/jaypay-rs/issues/220): circuit breaker と進行中の呼び出し数の上限。
- [#506](https://github.com/chrysaor/jaypay-rs/issues/506): 0.19.0 のリファクタリング。サービス内部の層も点検します。
- 0.21.0 の [#728](https://github.com/chrysaor/jaypay-rs/issues/728)、[#729](https://github.com/chrysaor/jaypay-rs/issues/729)、[#730](https://github.com/chrysaor/jaypay-rs/issues/730)、続いて 0.22.0 の [#731](https://github.com/chrysaor/jaypay-rs/issues/731) から [#735](https://github.com/chrysaor/jaypay-rs/issues/735) まで: 決定 0172 の精算ゲート。
- [#483](https://github.com/chrysaor/jaypay-rs/issues/483): payment-service についての決定。
