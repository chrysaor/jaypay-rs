# データとイベント

お金の記録がどこにあり、誰がどのデータを持ち、メッセージが何を保証するかを扱います。詳細は[メッセージの保証](../../message-guarantees.md)、[イベント](../../events.md)、[変更の記録](../../change-records.md)、[フローごとの状態](../../flow-states.md#ledger)の Ledger の節にあります。

## 現在のアーキテクチャ

```mermaid
flowchart LR
  request[id 付きのリクエスト] --> tx[一つのトランザクション: 状態、元帳の記録、メッセージ]
  tx --> outbox[(PostgreSQL の outbox とイベント)]
  outbox -->|少なくとも一回| kafka[(Kafka)]
  kafka --> inbox[inbox を持つ読み手]
  inbox --> readmodel[(読み取りモデル)]
  tx -.->|ベストエフォート| steps[管理コンソール用のフローのステップ]
```

現在の姿です。

- **所有**: サービスは自分のデータベースだけを読み書きします。他のサービスは HTTP で尋ねるか、イベントを追います。
- **元帳**: money-service が複式簿記の仕訳帳を持ち、すべての残高の基準は仕訳帳です。ウォレットは残高が変わった理由ごとにイベントも残します。hold は仕訳なしでウォレットの金額を確保し、引き落としは残高から確保分を引いた額までしか取りません。hold の確定は、hold を終えるトランザクションの中で仕訳を記録します。期限までに誰も終えなかった hold は money-service の定期処理が失効させ、確保した金額を再び使えるように戻します。
- **変更の識別子**: お金を変えるすべての変更にはリクエスト id があり、この id は行を削除しないテーブルのキーです。そのため、どれだけ後に再送されても何も動きません。元帳へ送ったコマンドは内容の指紋とともに保存され、同じ id に別の内容が来ると拒否します。
- **元帳の事実**: 記録された仕訳ごとに、その事実 `ledger.entry-posted` を同じトランザクションで outbox に書き、イベントの id を残します。事実は少なくとも一回 `jaypay.ledger.entries` に届きます。コマンドの応答を失った呼び出し側は、コマンドの識別子で元帳に結果を尋ねます。wallet-service が事実の最初の読み手です。チャージの saga は credit、hold、release の事実を inbox で受け取り、応答と同じ遷移に渡し、二つのうち先に来たほうがチャージを進めます。
- **二つの保証**: 失うとお金が変わるメッセージは、同じトランザクションで書いたテーブルで待ち、少なくとも一回送られます。フローのステップは起きたことを見せるだけなので、Kafka が受け取らなければ捨てます。
- **読み手**: 読み手は inbox で二つ目の写しを拒否し、読めないレコードはテーブルに退避して先へ進みます。
- **イベント**: バージョン付きの封筒を一つ使います。スキーマはこのリポジトリのファイルで、レジストリのサーバーはありません。
- **スキーマ**: 変更は前にだけ進み、前のリリースが新しいリリースの残したスキーマで動かなければなりません。規則はすべてサービスのコードにあり、トリガーはありません。
- **誰が変えたか**: 人による変更は、その変更のトランザクションの中で、人、理由、証拠とともに保存されます。
- **支払いの停止**: 新しい支払いを始めるかをどのサービスが決めるかは payment-service の一行が示し、その状態は payment-service から一時停止を経て money-service へ、前にだけ進みます。payment-service はその行が money-service を示すときだけ新しい支払いを始め、ほかの状態ではすべて閉じます。money-service は制御行を一つ、原因ごとにブロックを一つ持ち、新しい支払い仕訳はすべて自分のトランザクションでその制御行を読みます。[0174](../../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) と [0175](../../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) を参照してください。誰も使っていないデータベースは money-service から始まります。マイグレーションが制御を強制状態にし、payment-service は最初の支払いの前にその制御を一度だけ採用します。[0210](../../decisions/archive/0.22.0/0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md) を参照してください。すでに使われていた環境は、個別に決めて 0.21.0 で引き継ぎます。それまで payment-service は起動しません。[0211](../../decisions/archive/0.22.0/0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md) を参照してください。
- **支払いの見積もり**: payment-service は支払いの見積もりごとに世代と手数料を保存し、台帳の回答は依頼した世代についてのみ受け入れます。そのため前の見積もりへの回答は何も変えず、台帳が記録済みと回答していない見積もりでは送金を依頼しません。[0176](../../decisions/archive/0.21.0/0176-a-payout-is-asked-by-the-generation-of-its-quote.md) を参照してください。
- **返金の側**: 返金がその決済の支払いの前か後かは money-service が debit のロックの下で判定し、payment-service はその答えに従います。返金ごとに最初に尋ねた側を行に残します。[0177](../../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) を参照してください。返金を一度も送ったことのないデータベースはこの方式で始まります。送ったことのあるデータベースは 0.21.0 で切り替え、それまで payment-service は起動しません。[0214](../../decisions/archive/0.22.0/0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md) を参照してください。
- **古いチャージ**: wallet-service がチャージを引き継ぐ前に money-service が始めたチャージは、何も変更しない 1 行の下で一度だけ引退します。[0170](../../decisions/archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md) を参照してください。money-service がチャージを一度も始めたことのないデータベースは引退した状態で始まります。マイグレーションが admission を閉じ、その行を書きます。古いチャージが 1 件でもあるデータベースは 0.21.0 で引退し、それまで money-service は起動しません。[0233](../../decisions/archive/0.22.0/0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md) を参照してください。 それ以降のリリースも、そのようなデータベースでは起動しません。wallet-service はもう何もコピーも比較もしません。コピーされた `top_up` の行が一覧と再送に答え、新しい `requestId` は銀行に尋ねる前に台帳がその用途を示します。データベースに残る認証は、0.22.0 がその上でチャージを始められるようにするためだけのものです。
- **チャージのリクエスト ID の確保**: wallet-service が銀行への請求を送る前に、money-service がリクエスト ID を確保する。残高の変更と同じ元帳の一意制約を使う。確保の時点で仕訳は起きない。[処理の状態](../../flow-states.md#how-wallet-service-does-it)を参照。
- **保持期間**: 終わった saga と処理済みのメッセージは 30 日、ブローカーは 7 日、金融コマンドの識別子はその記録が残っている間。
- **加盟店未収金の償却**。仕訳帳は該当する加盟店の `MERCHANT_WRITE_OFF_EXPENSE` を借方に、同額の `MERCHANT_RECEIVABLES` を貸方に記録します。費用は元帳の照合に含まれます。回収と償却は無効の状態で、隔離した環境で模擬証憑を使って検証します。[元帳の運用手順](../../runbooks/ledger-reconciliation.md#read-the-runs)を参照してください。

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| リクエスト、再送、バックグラウンドの仕事がどんな順序で来ても、残高、元帳、相手方の帳簿が合う | Verified | money-service、remittance-service、payment-service の `tests/orders_of_events.rs`: PostgreSQL と他サービスの代役を相手にしたプロパティテスト |
| 再送されたメッセージは、どれだけ古くてもお金を動かさない | Verified | [メッセージの保証](../../message-guarantees.md)に挙げたテスト。行を削除することもある受け手についてのものです |
| 帳簿と元帳が食い違った加盟店だけ支払いが止まる | Verified | payment-service の `tests/merchant_reconciliation.rs` と `tests/settlement.rs` |
| inbox は、ブローカーがレコードを保持する期間より長くメッセージを覚えている | Verified | ブローカーに保持期間がないか、その期間が短くなければ gate が失敗します |
| イベントのスキーマが、発行側の書く内容と合っている | Verified | `tests/event_schemas.rs`、`tests/shapes.rs`、そして `docs` ステップの `scripts/verify/events.py` |
| 毎分すべてのインスタンスを通じて一つの実行が元帳を照合し、終わらなかった実行は合格にならない | Verified | money-service の `tests/reconciliation_runs.rs`、[0163](../../decisions/archive/0.20.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) |
| 支払いの停止と新しい支払い仕訳は一行で順序が決まり、ブロックはその原因が許す方法でだけ解除される | Verified | money-service の `tests/payout_control.rs` と `tests/reconciliation_runs.rs`、[0174](../../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) |
| 0.21.0 で引き継いだ後は money-service の制御だけが新しい支払いを決め、payment-service に残る停止は履歴である | Verified | 0.21.0 の引き継ぎが残した行で実行する payment-service の `tests/payout_authority.rs` と、money-service を自分のデータベースで実行する `tests/payout_control_of_money.rs`、[0175](../../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) と [0213](../../decisions/archive/0.22.0/0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md)。引き継いだ環境はまだありません |
| 古いチャージのないデータベースは引退した状態で始まり、古いチャージの痕跡が 1 つでもあるデータベースはそのまま残り、money-service は引退済みのデータベースでだけ起動する | Verified | saga の終わり方ごとに残る行で実行する money-service の `tests/top_ups_of_a_new_database.rs`、マイグレーションの実行中に始まるチャージと同時に走る 2 つのマイグレーションを含む、およびバイナリを実行する `tests/start_before_the_retirement.rs`、[0233](../../decisions/archive/0.22.0/0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md)。このマイグレーションが引退させたデータベースで 0.21.0 のコードを手で一度実行しましたが、残してあるテストがそれを繰り返すことはありません |
| 新しい `requestId` は、ほかのフローが使っていないと台帳が答えた後にだけチャージを始め、コピーされた古いチャージは再び請求されず、wallet-service 0.22.0 はこのリリースが作ったデータベースでチャージを始める | Verified | ローカルサーバーが money-service を演じる wallet-service の `tests/top_up_saga.rs`: 一覧と再送での 0.21.0 のコピー行、誰も認証していないコピー、台帳が示す用途のそれぞれ。および 0.22.0 の文で認証を読む `tests/rollback_to_0_22_0.rs`。0.22.0 のバイナリを実行するテストはありません |
| 通貨ごとにその通貨の行だけで合計が 0 になり、行のない entry と未知の account type の行を検出し、すべての account type が自分の統制を明示する | Verified | money-service の `tests/reconciliation_invariants.rs`、[0164](../../decisions/archive/0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md) |
| 元帳を銀行の残高と比べる | Implemented | [0080](../../decisions/archive/0.15.0/0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md)。一日分の照合は、前日に保存した合計より後の記録だけを読みます。[0121](../../decisions/archive/0.17.0/0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md)。大きな元帳で負荷をかけた速度は測り直していません。[#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| すべてのイベントが封筒に入って書かれる | Partial | 読み手は二つの形を両方読みます。発行側がどこまで進んだかは[イベント](../../events.md)にあります。[#413](https://github.com/chrysaor/jaypay-rs/issues/413) |
| リリース済みのマイグレーションは変わらない | Verified | gate の `migrations` ステップ |
| money-service は自分が作られたマイグレーションの上でのみサービスする | Verified | money-service の `tests/start_checks.rs`、[0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |
| 前のリリースが新しいスキーマで動く | Implemented | [CONTRIBUTING](../../../CONTRIBUTING.md#schema-changes) の規則です。前のイメージを新しいスキーマで起動してみる検査はありません |
| 元帳の応答と仕訳の事実のどちらが先に来ても、チャージは一度だけ進み、同じ事実が再び来ても何も変えない | Verified | PostgreSQL で動く wallet-service の `tests/top_up_saga.rs`。レコードは money-service が書く型で作る |
| wallet-service のチャージのうち、まだ変わりうるものと開いている finding があるものごとに元帳が持つ記録と比べ、前の一巡のあとに仕訳帳へ入ったチャージの仕訳ごとにチャージと比べる。一巡は毎時始まり、複数のインスタンスが引き継ぐ | Partial | PostgreSQL と money-service の経路を相手に動く wallet-service の `tests/ledger_pass.rs` と `tests/old_top_ups_read_again.rs`。一巡には共通の基準時点がなく、一致してもう動かないチャージと古い仕訳は [#899](https://github.com/chrysaor/jaypay-rs/issues/899) の lap がそこに届いたときだけ読み直し、その時間は測っておらず、元帳の復元は watermark が戻ったとき、walk が拒まれたとき、incarnation が違うときだけ気づきます。[制限](../../limitations.md#wallet-service)を参照。[0208](../../decisions/archive/0.22.0/0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md)、[0209](../../decisions/archive/0.22.0/0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md)、[0257](../../decisions/0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md)、[0258](../../decisions/0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md) で決定。[#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| remittance-service のリストにある送金ごとに、その状態が求める仕訳と仕訳ひとつずつ比べ、前の一巡のあとに仕訳帳へ入った送金の仕訳ごとに送金と比べる。一巡は毎時始まり、複数のインスタンスが引き継ぐ | Partial | PostgreSQL と money-service の経路を相手に動く remittance-service の `tests/ledger_pass.rs`、`tests/old_remittances_read_again.rs`、`tests/old_entries_read_again.rs`、`tests/scheduled_job.rs`、`tests/ledger_findings.rs` と、`alerts.test.yml` の 2 つのアラート。一巡には共通の基準時点がなく、一致してもう動かない送金は [#899](https://github.com/chrysaor/jaypay-rs/issues/899) の lap がそこに届いたときだけ読み直し、その時間は測っておらず、どの送金も指さない仕訳帳の古い仕訳はその lap がそこに届いたときだけ見つかり、銀行については何も言わず、検査を止める経路も実行を求める経路もまだありません。[制限](../../limitations.md#remittance-service)を参照。[0259](../../decisions/0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md)、[0260](../../decisions/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md)、[0262](../../decisions/0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md)、[0263](../../decisions/0263-a-finding-of-a-remittance-is-accepted-as-it-is-shown-and-an-entry-alone-only-after-the-ledger-was-asked.md)、[0265](../../decisions/0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md)、[0264](../../decisions/0264-the-lap-over-the-remittances-reads-the-whole-journal-by-key-and-keeps-only-entries-alone-that-are-new.md) で決定、[#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| payment-service の決済ごとに元帳が持つ引き落としと支払いの記録と一度比べ、開いている間と食い違う間は再び比べ、古い決済も一巡の終わりごとに少しずつ順に比べ直し、仕訳帳に新しく増えた決済と返金の仕訳ごとに決済や返金と比べ、返金ごとに元帳が記録した内容と比べる。一巡は毎時始まり、複数のインスタンスが引き継ぐ | Partial | PostgreSQL 上で money-service とともに動く payment-service の `tests/ledger_pass.rs`、`tests/ledger_walk.rs`、`tests/payouts_against_the_ledger.rs`、`tests/old_payments_read_again.rs`、`tests/refunds_against_the_ledger.rs`、`tests/refund_entries.rs`。一巡の結果はその一巡が読んだ決済と返金と仕訳だけを語り、dump で別のサーバーに移した後はしばらく仕訳帳をたどれません。[制限](../../limitations.md#payment-service)を参照。[0215](../../decisions/archive/0.22.0/0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md)、[0216](../../decisions/archive/0.22.0/0216-a-place-in-the-journal-is-given-up-for-good-and-an-entry-without-a-payment-is-asked-for-again.md)、[0218](../../decisions/archive/0.22.0/0218-the-refunds-are-checked-by-the-pass-over-the-payments-and-a-phase-clears-only-what-it-judged.md) で決定。[#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| 元帳が発行したイベントを読み手が漏れなく反映した | Planned | [0116](../../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) で決定。[#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| データベースを特定の時点へ復元する | Planned | [#240](https://github.com/chrysaor/jaypay-rs/issues/240)。今はデータボリュームを複製するものがありません。[クラスターの状態](../../cluster-state.md#gaps)を参照 |

## 目標アーキテクチャ

- 元帳は記録したものを事実として発行し、コマンドの結果をその識別子で答えます。[#359](https://github.com/chrysaor/jaypay-rs/issues/359)
- money-service は銀行取引を予定された資金移動と元帳行に結び付ける不変の割当記録を保存できます。割当処理はテストで検証します。 [0200](../../decisions/archive/0.22.0/0200-cash-reconciliation-allocates-each-movement-once.md)
- banking-service は、銀行が発行したと伝えた明細書の一覧を、受け取った明細書とは別に保管し、両方を money-service が読めるようにします。money-service は 1 分ごとに両方を読み、日ごとに単独で、一覧にあるその明細書であることと合計が合うことを確認して `cash_statement_pin` に固定します。確認できない日はその日だけを止め、前日の終了残高で始まらない最初の日からは合計だけが待ちます。 [0224](../../decisions/archive/0.22.0/0224-a-day-the-pass-cannot-verify-holds-only-itself.md)各行は同じ依頼を指す元帳の仕訳と突き合わせ、相手のないものは `cash_item` に未解決のまま残します。予約された支払いの仕訳は、受領記録の銀行取引番号を持つ行とだけ突き合わせます。 [0230](../../decisions/archive/0.22.0/0230-a-reserved-payout-is-matched-only-with-the-line-its-receipt-names.md)会員間送金の 2 つの仕訳のように、銀行側に相手のない同じ業務の 2 項目は、その業務の記録が完了を示すときに `cash_internal_pair` に 1 組として閉じます。 [0223](../../decisions/archive/0.22.0/0223-two-items-the-bank-has-no-other-side-of-are-closed-by-the-records-of-their-business.md) 1 回の確認の最後に、開始以降の元帳と銀行の動きが未解決の項目の分だけ異なるかを日ごとに判定し、その結果を `cash_bridge_result` に追記します。以前の結果は変更しません。 [0227](../../decisions/archive/0.22.0/0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md) 2 つの照会が結果と未解決の項目を示します。 判定は引き続き毎日の残高比較が行います。 [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- money-service のテストは、初回の支払い試行に PostgreSQL の共有上限を適用します。各予約は通貨と加盟店の上限内で支払い債務と試行を一度だけ記録します。 [0203](../../decisions/archive/0.22.0/0203-payout-reservations-share-a-durable-budget.md)
- money-service のデータベースで承認すると、[0203](../../decisions/archive/0.22.0/0203-payout-reservations-share-a-durable-budget.md) の上限ロックの下で、KRW 全体の上限と加盟店一社の KRW 上限をまとめて変更します。同じトランザクションで改変できない承認記録を保存します。承認時には二つの上限の変更前後の値を返し、元の承認者が再試行すると同じ結果を返します。既存の使用量は維持されます。
- money-service は一括送金用の支払いを記録し、自分の行から加盟店と支払日ごとに一括送金を一つ作り、使用量の一行に照らして送金を許可できます。要求は一括送金の対象を締め切るだけで、ジョブが下書きを分けて埋め、すべて埋まった下書きだけが一括送金になります。全体の上限と一括送金の最大金額がこれを制限します。加盟店ごとのロックが作成、許可、終了の順序を決め、使用量の行は最後にロックします。この経路は `MONEY_PAYOUT_DISPATCH_GRANTS` で切り替え、このリポジトリの値ファイルが有効にします。許可された一括送金は banking-service が送り、その証拠が短いトランザクション一つで一括送金を終えます。送金の完了と返金はそれぞれ銀行の仕訳一つとして記録し、拒否または取消の場合は決済を次の一括送金に残します。返金された決済も、銀行明細の一行が返金と一致し、加盟店の精算口座が返金元の口座と異なれば、次の一括送金に残します。その後、ジョブが決済を分けて確定、取消、または解放し、それが終わるまで加盟店は次の一括送金を受けません。[一括送金](../../flow-states.md#batches-of-the-payouts)と [0291](../../decisions/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) を参照してください。
- 定期照合で支払い回を確定する設定は値がなければ無効で、このリポジトリの値ファイルが `PAYOUT_DECIDING_ROUNDS` を有効にします。有効にすると検証中は新規の支払い仕訳と初回の送金許可を保留します。有効な照合結果で差異がなければ、通貨と加盟店の支払い回を一緒に進めます。[支払いの保留](../../flow-states.md#blocks-of-the-payouts)を参照してください。
- banking-service は一括送金ごとに試行を一つ残し、記録した時点の精算口座の版と支払日に結び付けます。送金を書き込むトランザクションの中で、口座の変更と同じロックを取って両方を確かめ直し、銀行に届いたことがなく、口座が変わったか支払日を過ぎた一括送金は `NOT_SENT` として閉じます。銀行が拒否した口座には、加盟店が口座を変えるまで次の一括送金を送りません。[0278](../../decisions/0278-banking-service-chooses-the-account-of-a-payout.md)、[0296](../../decisions/0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md)
- 銀行サービスは模擬銀行で確定した取消の証拠を資金移動の証拠とは別に送ります。台帳は未解決分の枠だけを一度解放し、元の回の使用量を維持します。矛盾する証拠が届くと予約を再び保留します。 [0245](../../decisions/0245-release-unresolved-usage-on-a-proven-cancellation.md) 台帳は銀行の確定した拒否も同じ方法で受け取り、どちらが予約を閉じたかを記録します。 [0284](../../decisions/0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) 銀行サービスは拒否も取消と同じ方法で証明してから送り、銀行の回答は直前の回答と異なるときだけ残します。 [0285](../../decisions/0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md)
- `failpoints` ビルドの隔離テストで、模擬銀行の検証済みの資金移動を確定します。台帳は証拠と仕訳を同時に記録し、未確定の支払いが使用している枠を一度だけ解放します。元のラウンドの使用量は維持されます。[テスト](../../testing.md#models)を参照してください。
- 台帳は予約済みの支払い試行に対する認証済みの証拠を受け取ります。銀行取引番号、確定コマンド、純支払額の仕訳を同時に記録します。同じ証拠を再送しても記録は一度だけです。 通常ビルドでは資金移動の確定が記録されると、未確定支払いの限度額に空きができます。台帳に保留が記録されている予約は、検証ラウンドが変わっても未確定支払いの上限に数えます。元のラウンドでは支払額を引き続き使用済みとして数えます。
- 銀行への照会結果と証拠の送信作業を同時に保存します。リースが切れると、別のインスタンスが同じ証拠だけを再送できます。証拠が矛盾する場合は確認が必要です。支払いの確定後に保留が届く場合もあります。台帳に保留を記録した時点から利用枠に再び算入し、既存の許可は維持します。このリポジトリの値ファイルが証拠と保留の送信を有効にします。新規の送金には引き続き、精算口座、0 より大きい上限、停止のない状態が必要です。
- 銀行サービスは同じ要求番号の通常振込と支払い試行を順番に処理します。両方の記録がある場合は通常の照会と取消を止めます。旧版の書き込み権限は別途遮断する必要があります。
- 支払い準備と模擬送金は値がなければ無効で、このリポジトリの値ファイルが両方を有効にします。[スイッチを有効にした場所](../../runbooks/payout-sender-cutover.md#where-the-switches-are-on)を参照してください。一括送金を依頼する決済サービスのジョブは0.23.0からスイッチなしですべてのインスタンスで動き、決済ごとに一件ずつ送金していた旧送金処理は削除しました。このジョブは加盟店の支払いをまず台帳に記録してから一括送金を依頼し、台帳が一括送金の資金が動き、すべての決済を確定したと答えた後にだけ決済を精算済みにし、一括送金が返金されたか保留された場合は止まります。準備を有効にすると、銀行側は身元を検証した決済サービスの一括送金だけを受け付け、一般送金を送金サービスからの承認済みの依頼に限ります。試行を先に保存し、その後で台帳に許可を尋ねます。許可が出ても、キーのロックの下でそのキーの銀行記録、証拠、配信がないことを確かめたトランザクションでだけ模擬銀行に送金し、そのトランザクションが予約の制御リビジョンを試行に書き込みます。再度の要求は、銀行にそのキーの記録がなければ台帳にもう一度尋ね、記録があれば銀行への照会だけを行います。[0272](../../decisions/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md)を参照してください。
- 決済サービスは、台帳に結果が現れるまで、準備を任せた決済の準備要求を実行のたびに直前に読んだ制御リビジョンで再送します。台帳の証拠が支払いの依頼と一致したときに一度だけ精算を完了します。初回の照会で全額返金も確認した場合でも、精算記録を残し、返金を別に表示します。後から生じた返金は、決済サービスが自分の位置より後に仕訳帳へ加わった仕訳を読んで知り、その仕訳が指す支払いだけを台帳に問い合わせます。[0290](../../decisions/0290-settlement-reads-the-journal-of-the-ledger-from-its-own-place-to-hear-of-a-return.md)
- この制限下で一般送金の初回依頼を受けると、銀行サービスは送金サービスに引き落としの確定と `TRANSFERRING` の状態を確認します。承認、送金依頼、送信許可を同じトランザクションで記録します。
- `failpoints` ビルドの隔離テストで、模擬銀行からの全額返戻を支払い確定仕訳の逆仕訳として記録します。逆仕訳により元の支払いの決済待ち残高が復活し、元の確定記録とラウンドの使用量は維持されます。[テスト](../../testing.md#models)を参照してください。
- banking-service は一括送金についての銀行の回答が前の回答と違うたびに記録し、その回答が証明するものを台帳への配信に加えます。送金の完了、口座が原因かどうかを含む拒否、取消、全額返金です。互いに矛盾する回答は一括送金を保留にします。台帳は種類ごとに一度だけ受け取ります。台帳の事実と矛盾する証拠は台帳でも一括送金を保留にし、その加盟店には新しい一括送金も許可も与えません。[状態](../../flow-states.md#a-batch-of-payouts-at-the-bank)を参照してください。
- 分離したテストでは、最初の支払い許可と同じロックを使って銀行の保留案件を台帳に反映します。台帳に保留がコミットされると、新たな許可や支払いの処理を拒否します。先にコミットされた許可は枠の使用量を維持し、照会のみ可能です。[テスト](../../testing.md#models)を参照してください。
- projection runner が位置一つ、lease、停止のない再構築でイベントを追い([#219](https://github.com/chrysaor/jaypay-rs/issues/219))、会員は自分のお金を動かしたすべてをその読み取りモデルの一覧で見ます([#218](https://github.com/chrysaor/jaypay-rs/issues/218))。
- 元帳が発行した id と、各読み手が反映した id を比べる検査を置きます。[#453](https://github.com/chrysaor/jaypay-rs/issues/453)
- 提案の段階で、決まっていないもの: メッセージを outbox の worker が運ぶか、change data capture が運ぶか。[#417](https://github.com/chrysaor/jaypay-rs/issues/417)

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.10.0 | 入金されたチャージが outbox を通って少なくとも一回 Kafka に届き、読み手は inbox で一度だけ数える | [0013](../../decisions/archive/0.10.0/0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md)、[0014](../../decisions/archive/0.10.0/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) |
| 0.13.0 | 状態をイベントとして保存し、イベントストアは PostgreSQL の上に直接作る | [0034](../../decisions/archive/0.13.0/0034-state-is-event-sourced-on-a-store-of-our-own.md) |
| 0.16.0 | 元帳の仕訳帳が基準になった | [0087](../../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) |
| 0.16.0 | バージョン付きの封筒一つ、ファイルとして置くスキーマ、退避されるレコード、保持期間の検査 | [0108](../../decisions/archive/0.16.0/0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md)、[0109](../../decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md)、[0106](../../decisions/archive/0.16.0/0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md)、[0107](../../decisions/archive/0.16.0/0107-the-broker-names-how-long-it-keeps-a-record-and-a-check-compares-it-with-the-inbox.md) |
| 0.17.0 | サービスの読み手が Kafka の consumer group になった | [0114](../../decisions/archive/0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md) |
| 0.17.0 | 金融コマンドの識別子と結果を、記録が残っている間保持する | [0118](../../decisions/archive/0.17.0/0118-the-identity-and-the-result-of-a-financial-command-are-kept-as-long-as-the-financial-record.md) |
| 0.18.0 | 元帳へ送ったコマンドに指紋が付き、加盟店の残高の行をコードが管理する | [0128](../../decisions/archive/0.18.0/0128-a-command-to-the-ledger-is-recorded-with-a-fingerprint-of-its-payload.md)、[0129](../../decisions/archive/0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) |
| 0.19.0 | 元帳のコードが仕訳を記録する前に検査する | [0138](../../decisions/archive/0.19.0/0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md) |
| 0.19.0 | hold がウォレットの金額を確保し、引き落としはそれに触れない | [0140](../../decisions/archive/0.19.0/0140-a-hold-sets-money-of-a-wallet-aside-and-names-where-its-capture-goes.md), [0142](../../decisions/archive/0.19.0/0142-a-hold-on-what-a-merchant-is-owed-is-released-or-expires-and-is-never-captured.md) |
| 0.19.0 | 元帳が記録した仕訳ごとに outbox で事実を一つ知らせる | [0143](../../decisions/archive/0.19.0/0143-each-posted-entry-of-the-ledger-is-told-as-one-fact-through-the-outbox.md) |
| 0.23.0 | 決済ごとの支払いのうち終わったものは、終わった状態だけを受け付けるテーブルに保管し、終わっていないものがあるデータベースでは起動しない | [0322](../../decisions/0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md) |
| 0.23.0 | 決済ごとに一件ずつ送金していた送金処理を削除し、加盟店には一括送金でだけ支払う | [0323](../../decisions/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md) |

## 次のステップ

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357)、[#358](https://github.com/chrysaor/jaypay-rs/issues/358)、[#359](https://github.com/chrysaor/jaypay-rs/issues/359)、[#453](https://github.com/chrysaor/jaypay-rs/issues/453): 0.19.0 の元帳の各段階。
- [#413](https://github.com/chrysaor/jaypay-rs/issues/413): 発行側が封筒を書きます。
- [#219](https://github.com/chrysaor/jaypay-rs/issues/219)、[#218](https://github.com/chrysaor/jaypay-rs/issues/218): projection runner と会員の一覧。
- [#465](https://github.com/chrysaor/jaypay-rs/issues/465): 実行のたびにテーブル全体を読む照合の仕事。
- [#457](https://github.com/chrysaor/jaypay-rs/issues/457): 記録が 300,000 件の元帳で、負荷テストの速度を測り直していません。
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): 復元を実際に行い、その後でお金を確認します。
