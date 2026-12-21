# インフラ

何がどこで動くかを扱います: ローカルのスタック、クラスター、Terraform が AWS に作るもの。詳細は [Terraform の案内](../../../infra/terraform/README.md)、[デプロイの案内](../../../deploy/README.md)、[クラスターの状態](../../cluster-state.md)にあります。環境ごとの root module、値、state は非公開のインフラリポジトリにあります。この文書はアカウント、アドレス、環境の値を書きません。

## 現在のアーキテクチャ

```mermaid
flowchart TB
  subgraph local[マシン一台]
    compose[Compose: すべての workload]
    kind[Argo CD のある kind クラスター]
  end
  subgraph aws[AWS、東京]
    lb[ロードバランサー、証明書、DNS] --> eks[EKS: サービス、サイト、ゲートウェイ、Kafka、Keycloak、可観測性]
    eks --> aurora[(Aurora PostgreSQL Serverless v2)]
    sm[Secrets Manager] --> eks
  end
  tf[このリポジトリの Terraform モジュール] --> aws
```

現在の姿です。

| 層 | 内容 | 定義されている場所 |
| --- | --- | --- |
| Compose | マシン一台にすべての workload、それぞれにメモリの上限 | `infra/docker/compose.yaml` |
| ローカルクラスター | kind。Argo CD が作業ツリーまたは環境リポジトリを読む | `make k8s-up`、`deploy/envs` |
| ネットワーク | 二つのゾーンにまたがる VPC、公開・非公開のサブネット、ゾーンごとの NAT ゲートウェイ | `modules/network` |
| クラスター | マネージドノードグループ一つの EKS | `modules/cluster` |
| データベース | Aurora PostgreSQL Serverless v2。接続がなければ止まり、PostgreSQL 18 | `modules/database` |
| 秘密の値 | Secrets Manager。External Secrets Operator がロールで読む | `modules/secrets` |
| サイト | 証明書、ロードバランサー、DNS レコード | `modules/sites` |
| CI のアクセス | 保存した鍵なしで GitHub Actions が引き受けるロール | `modules/ci-roles` |
| state | すべての環境の state を入れる S3 バケット一つ | `modules/state-bucket` |

- **適用する主体**: 人です。エージェントは読み、検査し、plan までを行います。
- **クラスターの中**: Kafka、Keycloak、ClickHouse、Prometheus、Alertmanager、Grafana がチャート一つから動きます。AWS ではデータベースがクラスターの外にあります。
- **git にないもの**: ボリュームの中のデータです。[クラスターの状態](../../cluster-state.md)にボリュームごとに一行あります。
- **メモリ**: 上限を超えたコンテナは、Compose では swap を使い、Kubernetes では落とされます。そのため新しい workload や変えた上限は、マージの前にローカルクラスターで試します。

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| モジュールが有効で、そのテストがアカウントなしで通る | Verified | `terraform` ステップ: `fmt`、`validate`、そして偽の provider を相手にした `test` |
| Compose とチャートが同じ workload を同じ上限で動かす | Verified | `charts` ステップが二つを比べます |
| すべてのサービスのプールが、rollout の間も PostgreSQL の接続数に収まる | Verified | gate の `scripts/verify/database_connections.py` |
| 環境のすべてのボリュームが説明されている | Verified | [クラスターの状態](../../cluster-state.md)に行のないボリュームがあると `docs` ステップが失敗します |
| AWS で環境が動く | Implemented | `dev`。2026-12-05 と 2026-12-06 の[振り返り](../../retrospectives/README.md)は、その最初の実行から出たものです |
| 二つ目の環境 | Not Implemented | `staging` と `prod` には workload がありません |
| データボリュームを複製する | Not Implemented | [クラスターの状態](../../cluster-state.md#gaps)の Gaps の表。[#240](https://github.com/chrysaor/jaypay-rs/issues/240) が復元を計画しています |
| ゾーンやリージョンを失っても耐える | Not Implemented | まだ issue がありません |
| 構成ごとのコストを、さばける負荷と比べる | Planned | [#242](https://github.com/chrysaor/jaypay-rs/issues/242) |
| 管理コンソールがネットワークの中からだけ応答する | Planned | [#192](https://github.com/chrysaor/jaypay-rs/issues/192) |

## 目標アーキテクチャ

- 環境リポジトリが workflow で `dev` を上げ下げし([#129](https://github.com/chrysaor/jaypay-rs/issues/129))、Terraform のリポジトリは実行ごとに環境の名前を示します([#223](https://github.com/chrysaor/jaypay-rs/issues/223))。
- EKS が NetworkPolicy を実際に適用します。[#202](https://github.com/chrysaor/jaypay-rs/issues/202)
- 特定の時点への復元を実際に行います。[#240](https://github.com/chrysaor/jaypay-rs/issues/240)
- 提案の段階で、決まっていないもの: `staging` と `prod` がいつクラスターを持つか、そしてコストと負荷の比較([#242](https://github.com/chrysaor/jaypay-rs/issues/242))。

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.10.0 | ローカルのクラスターが kind で動く | [0016](../../decisions/archive/0.10.0/0016-the-local-cluster-runs-on-kind.md) |
| 0.12.0 | Terraform の state は S3 に、環境は専用のリポジトリに | [0027](../../decisions/archive/0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) |
| 0.13.0 | AWS のデータベースは Aurora Serverless v2、すべての場所が PostgreSQL 18 | [0036](../../decisions/archive/0.13.0/0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md) |
| 0.14.0 | External Secrets Operator が Secret を埋め、Terraform がロードバランサーと DNS レコードを管理 | [0040](../../decisions/archive/0.14.0/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md)、[0041](../../decisions/archive/0.14.0/0041-terraform-owns-the-load-balancer-and-the-dns-records-of-the-sites.md) |
| 0.14.0 | Terraform のリポジトリがモジュールをバージョンで読む | [0047](../../decisions/archive/0.14.0/0047-the-terraform-repository-reads-the-modules-by-version.md) |
| 0.16.0 | ゾーンごとに NAT ゲートウェイ | [0102](../../decisions/archive/0.16.0/0102-a-nat-gateway-in-each-zone.md) |
| 0.17.0 | PostgreSQL が JIT なしで動く | [0120](../../decisions/archive/0.17.0/0120-postgresql-runs-without-jit.md) |

## 次のステップ

- [#202](https://github.com/chrysaor/jaypay-rs/issues/202): EKS のネットワークポリシー。
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): データの複製と復元。
- [#129](https://github.com/chrysaor/jaypay-rs/issues/129)、[#223](https://github.com/chrysaor/jaypay-rs/issues/223): 二つの非公開リポジトリ。
- [#242](https://github.com/chrysaor/jaypay-rs/issues/242): コストと負荷。
