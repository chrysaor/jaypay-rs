# DevOps

変更がどう検査され、ビルドされ、リリースされ、デプロイされ、戻されるかを扱います。詳細は [CONTRIBUTING](../../../CONTRIBUTING.md)、[デプロイの案内](../../../deploy/README.md)、[SECURITY](../../../SECURITY.md#automated-checks) の自動検査の節にあります。環境がいま何を動かしているかとデプロイの履歴は、ここではなく非公開の環境リポジトリにあります。

## 現在のアーキテクチャ

```mermaid
flowchart LR
  pr[Pull request] -->|gate とセキュリティ検査| main
  main -->|スタック全体の smoke 試験| release[release/X.Y.Z]
  release -->|一度だけビルド、スキャン、公開| candidate[候補のイメージとチャート]
  candidate -->|タグ: 同じ digest に新しい名前| version[vX.Y.Z]
  version -->|環境リポジトリの pull request| argo[Argo CD]
  argo --> cluster[クラスター]
```

現在の姿です。

| 段階 | 実行されるもの | 防ぐもの |
| --- | --- | --- |
| 開発者のマシン | `make verify`。すべての検査をコマンド一つで | 開発者と CI が別々のものを検査すること |
| Pull request | `ci.yml` が gate のすべてのステップを（バックエンドのテストは変更が影響する crate だけ）、`security.yml` がセキュリティの job を検査一つの後ろで実行し、`pull-request-labels.yml` が変わったファイルに応じて `schema`、`contract`、`workload`、`gate` のラベルを付ける | 壊れたコード、脆弱な依存、コミットされた秘密の値 |
| `main` への push | `smoke.yml` がすべてのイメージをビルドし、Compose でスタックを起動してシナリオを実行 | 別々には通り、一緒には失敗する組み合わせ |
| `release/**` への push | `release.yml` が両プラットフォームのビルドとスキャンを並行して実行し、amd64 イメージで smoke 試験を行い、公開専用のジョブがイメージのアーカイブを検証し、同じ push の CI と Security の成功を確認してから候補を公開します | 検査していないイメージ |
| タグ `vX.Y.Z` | 候補の digest にバージョンの名前を付けるだけでビルドしない。リリースブランチの先端でない場合や、タグのメッセージがその候補の digest の一覧を示さない場合は失敗 | 検査したものと違うリリース |
| 毎日 | `images.yml` が `main` または最新リリースの使う外部のイメージと、最新リリースのイメージをスキャンし、開いているアラートの要約がチャンネルへ届く | リリース後に公開された脆弱性 |

- **ブランチ**: 長く続くブランチは `main` 一つで、すべての変更は pull request で入ります。リリースブランチは `main` から切り出し、バックポートだけを受け取り、マージして戻すことはありません。タグは所有者の確認を待ちます。手順は [Release Flow](../../runbooks/release-flow.md) にあります。
- **デプロイ**: Argo CD はチャートに合わせてリソースを同期し、チャートから消えたリソースを削除して設定のずれを直します。外部の環境リポジトリから入力ファイルが消えても、ApplicationSet は既存の Application を保持します。デプロイは環境リポジトリの pull request 一つで、チャートのバージョンと workload ごとの digest を固定します。`make deploy-dev` が候補からその内容を書き、`make promote-prod` はそのバージョンが正式に公開された後に、`dev` が動かしているものをコピーします。Dev のコマンドは変更を書き込む前に、レンダリングしたマニフェストでサービス ID の互換性を確認します。[デプロイ、昇格、ロールバック](../../../deploy/README.md#deploy-promote-and-roll-back)を参照してください。 新しい外部クラスターでは、両方の ApplicationSet が固定したコミットから Pod ポリシーだけを先に同期します。許可と拒否を確認してから同じコミットの全アプリに広げ、ブランチの追跡を再開します。
- **リリースを戻す**: その pull request を revert します。スキーマは戻しません。前のリリースが新しいスキーマで動かなければならない理由です。 [戻せる最も古いリリース](../../runbooks/release-flow.md#the-oldest-release-to-go-back-to)である 0.23.0 より前には戻しません。
- **環境**: 各クラスターは `platform` と一つのワークロード環境を実行します。[kind](../../../deploy/README.md#local-cluster) は作業ツリーの `local` または環境リポジトリの `dev` を選びます。[外部クラスター](../../../deploy/README.md#a-cluster-that-exists)では `K8S_ENVIRONMENT` に `dev` または `prod` を指定します。

ローカルの Dev 互換性チェックでは、提案されたチャートのリビジョンを環境のスナップショットでレンダリングし、サービスの認証とプラットフォームのアラート経路を確認します。[デプロイの案内](../../../deploy/README.md#check-dev-compatibility-with-a-proposed-chart-revision)。

ローカル OCI 検証ではサービスチャートのパッケージと作業ツリーのレンダリングを比較し、固定したソースで Argo CD のマニフェスト生成を試します。[デプロイの案内](../../../deploy/README.md#local-oci-chart-rehearsal)。

[Dev のインベントリ演習](../../runbooks/runtime-image-inventory.md)では模擬コンテナをリポジトリ、プラットフォーム、子マニフェストのダイジェストごとにまとめます。提供された Trivy レポートとスナップショットを照合し、スキャンに失敗した件数を集計します。

`main` のネイティブ amd64 Smoke は、実験を有効にすると検証済みの依存レイヤーを再利用できます。既定では無効です。決定 [0293](../../decisions/0293-main-smoke-can-reuse-verified-build-dependencies.md) を参照してください。

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| CI と開発者のマシンが同じ gate を実行する | Implemented | `ci.yml` がすべてのステップで `make verify` を呼びます。pull request と開発者のマシンは影響を受ける crate を、`main` とリリースブランチはすべての crate をテストします。[0294](../../decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) |
| gate が、捕まえると言ったものを実際に捕まえる | Verified | `make verify-selftest` が検査ごとに欠陥を仕込み、検査が変わりうるときに CI がこれを実行します。[0105](../../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| リリースは検査を通ったその候補である | Implemented | `scripts/release/release_publication.py` とそのテスト。リリースには、タグが示した digest の一覧が付きます。[0247](../../decisions/archive/0.23.0/0247-a-release-is-the-list-of-digests-its-tag-names.md)。workflow 自体はリリースブランチでしか動かないため、直した内容は次のリリースで初めて実行されます |
| イメージが、自分をビルドした workflow と commit を示す | Implemented | イメージごとに証明が付きます。証明のない候補はタグが、証明のない digest は `make deploy-dev` と `make promote-prod` が拒否します。[0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md)。最初の実行は 0.19.0 の候補です |
| イメージが中身の一覧を持つ | Implemented | プラットフォームごとに一覧二種類(CycloneDX と SPDX)を digest への証明として付けます。[0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md)。最初の実行は 0.19.0 の候補です |
| 有効な証明のないイメージをクラスターが拒否する | Implemented | AWS の環境では Kyverno が拒否し、ローカルクラスターでは警告します。[0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md)。AWS ではまだ動いていません |
| 規則に反した pod をクラスターが拒否する | Implemented | `make deploy-dev` と `make promote-prod` が環境リポジトリの digest の隣に拒否を書き、ローカルクラスターは警告します。[0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md)。AWS ではまだ動いていません |
| デプロイを戻す | Implemented | [デプロイの案内](../../../deploy/README.md#gitops)の手順。実際に行った記録はここにありません |
| スキーマの変更がそれを必要とする pod より先に実行される | Partial | money-service のみ: `service` チャートの Job 二つが sync wave で Deployment より先に実行され、pod は自分が作られた基準でないスキーマでは起動しない、[0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md)。まだこれを sync したクラスターはない |
| 候補が人手なしで `dev` に上がる | Not Implemented | 人が `make deploy-dev` を実行し、pull request を開きます |
| 反映の後でデプロイを確認する | Partial | `make k8s-smoke` があり、人が実行します |
| 一部のトラフィックへ先に出し、自分で止まる | Planned | [#32](https://github.com/chrysaor/jaypay-rs/issues/32) |
| 本番と同じ環境で先に試す | Not Implemented | `staging` は空で、`prod` は値だけがありクラスターがありません |
| 変更がどれだけ頻繁に、どれだけ速く出るかを測る | Not Implemented | まだ issue がありません |

## 目標アーキテクチャ

- 環境リポジトリが Argo CD の設定を持ち、チャートはバージョンで出ます。[#194](https://github.com/chrysaor/jaypay-rs/issues/194)
- リリース候補を半分の時間で公開します。gate は一度、イメージのビルドも一度。[#396](https://github.com/chrysaor/jaypay-rs/issues/396)
- 提案の段階で、決まっていないもの: 候補が `dev` へのデプロイの pull request を自分で開き、反映の後に smoke 試験が走り、環境リポジトリの記録がデプロイごとにリポジトリ別の commit と workload 別の digest を残すこと。

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.10.0 | Dockerfile 一つがすべてのサービスを distroless 上の静的バイナリとしてビルド | [0002](../../decisions/archive/0.10.0/0002-one-dockerfile-for-every-rust-service.md) |
| 0.10.0 | ローカルのクラスターが kind で動く | [0016](../../decisions/archive/0.10.0/0016-the-local-cluster-runs-on-kind.md) |
| 0.14.0 | 環境は local、dev、staging、prod で、候補がチャートをバージョンで公開 | [0043](../../decisions/archive/0.14.0/0043-the-environments-are-local-dev-staging-and-prod.md)、[0045](../../decisions/archive/0.14.0/0045-a-release-candidate-publishes-its-charts-by-version.md) |
| 0.15.0 | スタックが外部のイメージをスキャン | [0084](../../decisions/archive/0.15.0/0084-the-stacks-scan-the-third-party-images-they-run.md) |
| 0.16.0 | 検査が変わりうるときに CI が selftest を実行し、バックエンドのテストを三つの job に分割 | [0105](../../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 0.19.0 | セキュリティの job が変わった部分に応じて検査一つの後ろで動き、アラートが二つのチャンネルへ届く | [0130](../../decisions/archive/0.19.0/0130-the-security-jobs-run-by-what-changed-behind-one-gate.md)、[0132](../../decisions/archive/0.19.0/0132-security-notices-go-to-two-channels-and-hold-counts-and-links.md) |
| 0.19.0 | 候補のイメージが出所の証明を持ち、タグがこれを確認 | [0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md) |
| 0.19.0 | gate の selftest が四つの job で同時に動き、変更履歴の一行だけの変更では動かない | [0135](../../decisions/archive/0.19.0/0135-the-self-test-runs-in-four-jobs-and-not-for-a-line-of-the-changelog-alone.md) |
| 0.20.0 | pod を作るときに Kyverno がイメージの出所の証明を確認し、環境リポジトリが規則に反した pod を拒否 | [0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md)、[0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) |
| 0.24.0 (unreleased) | 同じ push の検査結果を利用し、スキャン済みの amd64 イメージで smoke 試験を実行します | [0188](../../decisions/0188-release-candidates-use-the-gate-of-the-same-push.md) |
| 0.21.0 | money-service のマイグレーションが Deployment より先に Job で実行される | [0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |
| 0.23.0 | 長く続くブランチは `main` 一つで、リリースは自分のブランチの先端にタグを付ける | [0246](../../decisions/archive/0.23.0/0246-release-flow-with-one-main-branch.md) |
| 0.23.0 | リリースに digest の一覧を付け、`prod` はロックされたリリースだけを受け取る | [0247](../../decisions/archive/0.23.0/0247-a-release-is-the-list-of-digests-its-tag-names.md) |
| 0.23.0 | pull request は影響を受ける crate をテストし、`main` はすべてをテスト | [0294](../../decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) |

## 次のステップ

- [#493](https://github.com/chrysaor/jaypay-rs/issues/493): 候補ごとに、動いているスタックのゲートウェイをスキャン。
- [#396](https://github.com/chrysaor/jaypay-rs/issues/396): より速い候補。
- [#194](https://github.com/chrysaor/jaypay-rs/issues/194)、[#129](https://github.com/chrysaor/jaypay-rs/issues/129): 環境リポジトリ。
- [#32](https://github.com/chrysaor/jaypay-rs/issues/32): 判定を通る rollout。
