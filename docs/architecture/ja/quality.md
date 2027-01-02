# 品質

何をどう試験し、どの主張にどんな根拠があるかを扱います。詳細は[テスト](../../testing.md)、[負荷](../../load.md)、[トラフィック](../../traffic.md)、[CONTRIBUTING](../../../CONTRIBUTING.md#the-gate) の The gate の節にあります。

## 現在のアーキテクチャ

```mermaid
flowchart TB
  unit[domain の単体テスト] --> integration[コンテナの PostgreSQL と Kafka を相手にしたサービスのテスト]
  integration --> fault[停止地点のテストと、イベントの順序を入れ替えるプロパティテスト]
  fault --> smoke[Compose とローカルクラスターでのスタック全体の smoke 試験]
  smoke --> traffic[銀行の障害を混ぜたトラフィックとお金の確認]
  traffic --> load[基準線と比べる負荷の測定]
```

現在の姿です。下へ行くほど実行のコストが大きく、実行の頻度は低くなります。

- **お金の不変条件**: すべての移動は一度だけ起き、元帳は貸借が合い、ウォレットと元帳と相手方の帳簿が一致します。テストはこれを例としてではなく、各ケースの後の確認として書きます。
- **わざと起こす障害**: すべての書き込みと呼び出しの前後でプロセスを止め、ネットワークが応答を失うか遅らせ、リクエストが任意の順序で、また同時に届きます。
- **応答**: サービスは応答ごとにステータスと本文をファイルと比べます。応答を変えるとそのファイルが変わります。
- **契約**: イベントはスキーマと突き合わせ、[API の契約](../../api-contract.md)の endpoint の一覧はコードから書き出します。
- **gate**: `make verify` がすべての検査を実行し、selftest が検査ごとに欠陥を仕込んで失敗することを確かめます。
- **規則**: 失敗するテストを先に書き、時間に頼るテストは push の前に五回以上実行します。
- **負荷**: ツールが毎秒のチャージ、決済、送金の件数を測り、どのマシンで測ったかを記した基準線と比べます。

## 評価

| 障害または主張 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| 二つの書き込みの間や呼び出しの前後でプロセスが落ちる | Verified | money-service、remittance-service、payment-service、banking-service の `tests/failpoints.rs` |
| リクエスト、再送、バックグラウンドの仕事が任意の順序で来る | Verified | 三つのサービスの `tests/orders_of_events.rs`。ケースごとにイベント 30 個まで |
| ネットワークが銀行の応答を失う、遅らせる、切る | Verified | money-service の `tests/network_faults.rs` |
| プールの接続がすべて使われているか、ロックが取られている | Verified | 共通ライブラリの `tests/database_pool.rs` と `tests/database_locks.rs`、そして[テスト](../../testing.md)に挙げたサービスごとのテスト |
| Kafka がレコードを再送するか、読めないレコードを送る | Verified | 二つの読み手の `tests/kafka.rs` |
| 銀行の障害を混ぜたトラフィックの下のスタック全体 | Partial | `make traffic` がお金を確認します。人が始め、これを実行する workflow はありません |
| 二つのトランザクションがデッドロックする | Partial | 数えて応答します。money-service の `tests/lock_order.rs` がウォレットと残高行のロックの順序を確認し、それ以外のロックの順序を確認するものはありません |
| 停止、解除、銀行への二度目の試行の各段階がどの順序でも来る | Partial | `models` ステップは[テスト](../../testing.md#models)に記載した精算ルールを検証します。モデルはコードとは別で、コードのテストは [#729](https://github.com/chrysaor/jaypay-rs/issues/729)、[#730](https://github.com/chrysaor/jaypay-rs/issues/730)、[#731](https://github.com/chrysaor/jaypay-rs/issues/731) で加えます |
| バックエンドに変更がなくても CI がオフラインの知識検索を検査する | Verified | 独立した `knowledge` ジョブがエージェントのロックファイルを使って `make knowledge` を実行します。 |
| スタックを遅くし、再起動と飛ぶ時計を混ぜて動かす | Planned | [#344](https://github.com/chrysaor/jaypay-rs/issues/344) |
| サイトがブラウザーで動く | Planned | [#343](https://github.com/chrysaor/jaypay-rs/issues/343) |
| PostgreSQL がフェイルオーバーするか、ボリュームを失う | Not Implemented | [#240](https://github.com/chrysaor/jaypay-rs/issues/240) が訓練を計画しています |
| ゾーン一つ、またはクラスター全体を失う | Not Implemented | まだ issue がありません |
| 遅延やスループットの目標が定められている | Not Implemented | 基準線はスタックができる量を述べるだけで、すべき量を述べません |

## 目標アーキテクチャ

- リリースごとに、その前にスタックを遅くし、再起動と飛ぶ時計を混ぜて動かす検査。[#344](https://github.com/chrysaor/jaypay-rs/issues/344)
- ブラウザーテストが、精算サイト、承認、返金、加盟店コンソール、ショップを覆います。[#343](https://github.com/chrysaor/jaypay-rs/issues/343)
- すべてのサービスが endpoint を OpenAPI で記述します。[#245](https://github.com/chrysaor/jaypay-rs/issues/245)
- 提案の段階で、決まっていないもの: リリースを測る基準となる遅延とスループットの目標。

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.11.0 | cargo-deny が gate で動く | [0021](../../decisions/archive/0.11.0/0021-cargo-deny-checks-the-rust-dependencies.md) |
| 0.16.0 | 検査が変わりうるときに CI が gate の selftest を実行 | [0105](../../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 0.16.0 | イベントのスキーマがファイルになり、gate がコードと突き合わせる | [0109](../../decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md) |
| 0.17.0 | 元帳が出した事実の配達をイベント id で確認 | [0116](../../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) |
| 0.19.0 | テストが Java のリリースなしに、各サービスを自分の基準で記述 | [#410](https://github.com/chrysaor/jaypay-rs/issues/410) |

バグが gate を通り抜けた後に加えたテストは、[振り返り](../../retrospectives/README.md)に書かれています。

## 次のステップ

- [#344](https://github.com/chrysaor/jaypay-rs/issues/344): 遅いスタック。
- [#343](https://github.com/chrysaor/jaypay-rs/issues/343): ブラウザーテスト。
- [#245](https://github.com/chrysaor/jaypay-rs/issues/245): OpenAPI。
