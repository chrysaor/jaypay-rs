# 運用

何を観測し、どのアラートが誰に届き、運用者が何をするかを扱います。詳細は[可観測性](../../observability.md)、[アラート](../../alerts.md)、[運用手順](../../runbooks/README.md)、[フローごとの状態](../../flow-states.md)、[負荷](../../load.md)にあります。

## 現在のアーキテクチャ

```mermaid
flowchart LR
  services[サービス] -->|OTLP の trace、stdout のログ| collector[OpenTelemetry Collector]
  collector --> clickhouse[(ClickHouse)]
  services -->|メトリクス| prometheus[(Prometheus)]
  prometheus -->|ルール| alertmanager[Alertmanager]
  alertmanager --> channels[Slack と Discord]
  clickhouse --> grafana[Grafana]
  prometheus --> grafana
  operator[運用者] --> grafana
  operator --> consoles[管理コンソールと精算サイト]
```

現在の姿です。

- **シグナル**: JSON のログと trace は ClickHouse に 72 時間、メトリクスはクラスターごとに対象環境の Prometheus に保持します。保持期間の目標は Local が 3 日、Dev が 7 日、Prod が 35 日です。ストレージと証拠の確認方法は[分離の運用手順](../../runbooks/observability-isolation.md)を参照してください。ログの一行には、そのリクエストの trace id が入っています。 Kubernetes のアプリケーション trace に Pod UID と Deployment のリビジョンを記録します。[Dev ロールアウトのリハーサル](../../runbooks/rollout-dev.md)では入力した集計値で判定を試し、段階の計画と照合できます。Dev の決済ジョブは Ready な Pod を IP ごとにスクレイプし、リハーサル用の HTTP 5xx のエラーバジェット消費率を記録します。リビジョン別の SLO の検証には、信頼できるリビジョンの対応付け、欠落のないメトリクス、保持期間の延長が必要です。 [決済のエラーバジェットレポート](../../runbooks/payment-budget.md) は、入力した日別の集計から二つの目標の残りの予算をオフラインで計算します。 実測値には、日ごとに対象環境が一致し、申告した各決済レプリカの観測に欠落がないことが必要です。 追加の検査では両グループの Pod UID ごとに入力された観測区間、リビジョン、イメージダイジェストを照合します。 Dev の模擬演習では構成が変わらない区間の Pod と EndpointSlice の記録をリリースマニフェストおよび Prometheus の元のサンプルと照合します。
- **アラート**: すべてのルールに重大度があります。`critical` はお金が誤って動いたか、全員に対して止まったという意味で、人がすぐ動きます。`warning` は人の対応を待つ仕事があるという意味です。Alertmanager はアラートをまとめ、別のアラートで説明できるものは抑え、Slack と Discord へ送ります。
- **人を待つ仕事**: 自分では終わらないフローはすべて、状態、画面の一覧、そして誰がなぜどの証拠で処理したかを残す操作を持ちます。[運用手順](../../runbooks/README.md)は、精算、支払いの停止、元帳の照合、加盟店の照合、返金の統制、金額別の承認、支払いの上限、支払い権限の引き継ぎ、復旧後の支払い制御を扱います。
- 支払い上限を変更する際は、理由と参照情報を money-service のデータベースに記録します。新規申請と承認には、支払い上限の強制適用と、全体を対象とする有効な `STAFF` 停止が必要です。次の支払い回を決める照合が進行中の場合は受け付けません。[支払い上限の運用手順](../../runbooks/payout-budget-limits.md)を参照してください。
- **ヘルスチェック**: readiness は PostgreSQL に従い、liveness は従いません。そのためデータベースが止まると、pod は再起動せずにトラフィックから外れるだけです。
- **保護**: サービスは同時に 64 を超えるリクエストを断り、接続やロックを得られなかったリクエストには、もう一度来るよう答えます。
- **トラフィック**: 本番を除くすべての環境で、生成器がチャージ、送金、決済を作り続けるので、ダッシュボードとアラートに見せるものがあります。
- **障害の後**: `main` に届いた、または gate を通り抜けたバグは、直す pull request に[振り返り](../../retrospectives/README.md)を一緒に残します。

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| すべてのアラートルールが、鳴るべきときに鳴る | Verified | `charts` ステップで `promtool` がルールごとにテストを実行します |
| 各アラートに運用領域が一つ割り当てられる | Verified | `charts` で[領域の一覧](../../alert-areas.json)と全アラートルールを照合します。通知は引き続き重大度に従います。 |
| 検査結果が古くなっても未解決の問題が残る | Partial | [オフライン検証](../../alerts.md#reading-a-series-during-an-outage)で未解決の問題と確認不能の状態を同時に保持します。ライブ画面にはまだ接続していません。 |
| アラートが重大度に応じて届けられる | Verified | `scripts/verify/check-alert-delivery.sh` が、メッセージを記録するローカルのサーバーを相手に確認します。実際の workspace へ送ってみる検査はありません |
| フローが止まりうるすべての状態に一覧と操作がある | Partial | [フローごとの状態](../../flow-states.md#gaps)の Gaps の表: 一つ開いています。[#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| money-service を復旧した後に支払い制御を戻す | Partial | 新しい incarnation を採用するリクエストは payment-service の `tests/payout_adoption.rs` で実行します。復旧したデータベースでの予行はしていません。[#240](https://github.com/chrysaor/jaypay-rs/issues/240) |
| スタックが毎秒 300 件のチャージに追いつく | Verified | [負荷](../../load.md)の 2026-12-11 の測定: サービスごとにインスタンス一つ、Compose、マシン一台 |
| データベースが 5 秒止まっても失敗するリクエストがない | Verified | 同じ文書。毎秒 160 件のチャージ、再試行する呼び出し側が前提 |
| 一つの加盟店に毎秒 500 件の決済 | Partial | 追いつきません。[#488](https://github.com/chrysaor/jaypay-rs/issues/488) |
| payment-service と remittance-service が負荷の下でメモリの上限内にとどまる | Partial | 再起動します。[#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| データを失った後に復元する | Planned | [#240](https://github.com/chrysaor/jaypay-rs/issues/240)。今はデータボリュームを複製するものがありません |
| フローの id からそのログと trace へたどる | Planned | [#211](https://github.com/chrysaor/jaypay-rs/issues/211) |
| 72 時間を超えるログの保持方針がある | Planned | [#145](https://github.com/chrysaor/jaypay-rs/issues/145) |
| 可用性や遅延の目標を定めて測る | Planned | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| オンコールがある | Not Implemented | メンテナーは一人です |

## 目標アーキテクチャ

- 特定の時点への復元を実際に行い、その後でお金を確認します。[#240](https://github.com/chrysaor/jaypay-rs/issues/240)
- フローの id からそのログと trace へたどり([#211](https://github.com/chrysaor/jaypay-rs/issues/211))、すべてのログ呼び出しのレベルを見直します([#144](https://github.com/chrysaor/jaypay-rs/issues/144))。
- サービス間の呼び出しに circuit breaker を置きます。[#220](https://github.com/chrysaor/jaypay-rs/issues/220)
- リリース前に、スタックを遅くし、再起動と飛ぶ時計を混ぜて動かす検査を置きます。[#344](https://github.com/chrysaor/jaypay-rs/issues/344)
- 初期目標に対して実測してからアラートに適用します。

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.10.0 | stdout の JSON ログ、OTLP の trace、コンテナのログファイルを読む Collector | [0003](../../decisions/archive/0.10.0/0003-logs-on-stdout-traces-over-otlp.md)、[0004](../../decisions/archive/0.10.0/0004-collector-reads-the-stdout-of-rust-services.md) |
| 0.12.0 | readiness は PostgreSQL に従い、liveness は従わない | [0026](../../decisions/archive/0.12.0/0026-readiness-follows-postgresql-and-liveness-does-not.md) |
| 0.12.0 | 本番を除くすべての環境でトラフィック生成器が動く | [0031](../../decisions/archive/0.12.0/0031-a-traffic-generator-runs-in-every-environment-but-production.md) |
| 0.14.0 | worker が panic の後も生き残り、その回数を数える | [0059](../../decisions/archive/0.14.0/0059-a-worker-outlives-a-panic-and-counts-it.md) |
| 0.15.0 | アラートが Alertmanager を通って重大度別に Slack と Discord へ届く | [0081](../../decisions/archive/0.15.0/0081-alerts-reach-slack-and-discord-through-alertmanager-by-severity.md) |
| 0.15.0 | 接続プール 10、ロック待ち 1 秒 | [0098](../../decisions/archive/0.15.0/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md)、[0100](../../decisions/archive/0.15.0/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md) |
| 0.17.0 | サービスが同時に 64 リクエストを処理し、文は長くても 10 秒実行 | [0125](../../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md)、[0123](../../decisions/archive/0.17.0/0123-a-statement-runs-for-ten-seconds-at-most.md) |

## 次のステップ

- [#449](https://github.com/chrysaor/jaypay-rs/issues/449)、[#488](https://github.com/chrysaor/jaypay-rs/issues/488): 負荷の下でのメモリと残高の行。
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): 復元の訓練。
- [#211](https://github.com/chrysaor/jaypay-rs/issues/211)、[#144](https://github.com/chrysaor/jaypay-rs/issues/144)、[#145](https://github.com/chrysaor/jaypay-rs/issues/145): ログ。
- [#344](https://github.com/chrysaor/jaypay-rs/issues/344): リリース前の遅いスタック。
- [#425](https://github.com/chrysaor/jaypay-rs/issues/425): 受け取る額より支払う額が多い加盟店。
