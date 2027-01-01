# セキュリティ

誰が何をでき、信頼はどこで終わり、何がサプライチェーンを守るかを扱います。詳細は [SECURITY](../../../SECURITY.md)、[デプロイの案内](../../../deploy/README.md)の Network policy と Admission policy の節、[変更の記録](../../change-records.md)にあります。

## 現在のアーキテクチャ

```mermaid
flowchart LR
  person[顧客、スタッフ、パートナー] -->|ログイン| keycloak[Keycloak]
  person -->|トークン| gateway[ゲートウェイ: トークン、ロール、グループ、レート制限]
  merchant[加盟店のサーバー] -->|API キー| gateway
  gateway -->|ゲートウェイのサービストークン| service[サービス]
  service -->|service account のトークン| other[他のサービス]
  service --> db[(自分のデータベース)]
  secrets[Secrets Manager または .env] --> service
```

現在の姿です。

- **人**: Keycloak が三つの realm に資格情報を持ちます。ゲートウェイはすべての経路でトークンを、管理コンソールではロールを、精算サイトではロールとグループを確認します。サービスは誰もログインさせません。
- **加盟店**: 加盟店のサーバーは API キーで呼び出し、JayPay は送る webhook に署名します。
- **サービス**: Kubernetes ではサービスが service account のトークンで自分の名前を証明し、受け手は署名、対象、そしてその呼び出し元がその経路を呼んでよいかを確認します。NetworkPolicy も同じ呼び出しだけを許します。Compose スタックも同じ証明を確認し、トークンはローカルの発行器がワークロードごとのボリュームに書き込みます。[Compose の身元証明の手順](../../runbooks/compose-identity.md)
- money-service は、banking-service からの直接の呼び出しと検証できた要求にだけ一括送金の許可を与え、銀行が一括送金を処理した結果もその要求でだけ受け付けます。認証後はトークンを削除し、検証した呼び出し元と宛先をリクエスト内に保持します。ゲートウェイ経由の要求や名前の申告だけではこの証明は得られません。
- データベース所有者の関数 `request_payout_batch_limit` と `approve_payout_batch_limit` を使う申請者と承認者は、それぞれ異なる個人用データベースログインを使います。マイグレーションはこれらの関数の実行権限を新たに付与しません。
- **人が行うお金の操作**: 人、理由、証拠とともに保存され、金額が一定以上なら二人目を待ちます。
- **データ**: 現在のデプロイ設定では Vault の鍵で会員のメールアドレスを封印します。AWS 移行のオフライン検証では、別途注入した鍵を既存のサービスが作成した独立した検証データで確認してから、データベースに接続します。クラスター外のデータベースには、証明書を検証する TLS で接続します。
- **秘密の値**: デプロイ設定では環境変数で受け取り、値を Git に保存しません。AWS では External Secrets Operator が Secrets Manager から埋めます。明示的に有効化する会員鍵の供給元は Kubernetes API で指定された不変の Secret 一つを読み、データベースに接続する前に承認済みの UID と元の書き込み処理が作成した検証データを確認します。[0330](../../decisions/0330-membership-reads-one-named-key-at-startup.md) を参照してください。
- **Pod**: root でない数値のユーザー、権限昇格なし、digest で固定したイメージ、メモリの上限。API サーバーが三つの規則を確認します。規則に反した pod を AWS の環境では拒否し、ローカルクラスターでは警告します。
- **イメージ**: このリポジトリのイメージが `release.yml` の署名した出所の証明を持つかを Kyverno が確認します。AWS の環境では証明のない pod を拒否し、ローカルクラスターでは警告します。
- **サプライチェーン**: CodeQL、ファイルとイメージに対する Trivy、gitleaks、依存のレビュー、cargo-deny、npm パッケージの規則、workflow に対する zizmor。Dependabot は新しいリリースを 5 日待ちます。リリース済みのイメージは毎日スキャンし直します。

[イメージの照合演習](../../runbooks/runtime-image-inventory.md)では証拠が足りない件数と複数のリリースに該当する件数を示します。オフラインのレポートコマンドは、提供された Trivy の結果を確認し、評価日を基準にリポジトリの例外ポリシーを適用します。

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| サービスは名前を証明できない呼び出し元を拒否する | Verified | ローカルクラスターの `make k8s-smoke` が、拒否されるべきトークンを送ってみます。`make smoke` は Compose で、トークンのない呼び出し、トークンなしでゲートウェイ名だけを送った呼び出し、ゲートウェイのトークンに別の名前を付けた呼び出しをサービスが拒否することを確認します |
| コードが許した呼び出し元と、ネットワークが許した呼び出し元が同じ | Verified | `charts` ステップが `callers.json` と NetworkPolicy を比べます |
| 許されていない呼び出しをネットワークが止める | Partial | ローカルクラスターは止めます。EKS は止めません。[#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| 規則に反した pod を拒否する | Implemented | `make deploy-dev` と `make promote-prod` が環境リポジトリに拒否を書き、ローカルクラスターは警告し、`charts` ステップが両方をレンダーします。[0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md)。AWS ではまだ動いていません |
| 秘密の値が git に入らない | Implemented | すべての pull request の commit に gitleaks を実行し、秘密のように読める名前には literal を入れません |
| 既知の脆弱性がビルドか毎日のスキャンを失敗させる | Implemented | [SECURITY](../../../SECURITY.md#automated-checks) の検査。外部のイメージに開いている検出が一つあります。[#479](https://github.com/chrysaor/jaypay-rs/issues/479) |
| イメージが自分をビルドしたものを示す | Implemented | 証明のない digest は `make deploy-dev` と `make promote-prod` が拒否します。[0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md)。最初の実行は 0.19.0 の候補です |
| 出所の証明のないイメージをクラスターが拒否する | Implemented | AWS では Kyverno が拒否し、ローカルクラスターでは警告し、`make k8s-admission-check` が証明のある pod とない pod を送ります。[0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md)。AWS ではまだ動いていません |
| スタッフが二つ目の認証手段でログインする | Partial | 提供していますが、強制していません |
| サービス間のトラフィックを暗号化する | Planned | [#306](https://github.com/chrysaor/jaypay-rs/issues/306) |
| サービスごとにデータベースのロールが分かれ、Kafka が接続者を確認する | Planned | [#19](https://github.com/chrysaor/jaypay-rs/issues/19) |
| money-service は何も所有しないロールで接続し、それ以上を持つと起動しない | Verified | money-service の `tests/privileges.rs` と `tests/start_checks.rs`、[0194](../../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md)、[0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md)。ほかのサービスは管理者で接続する、[#19](https://github.com/chrysaor/jaypay-rs/issues/19) |
| 動いているスタックを外からスキャンする | Partial | OWASP ZAP baseline scan が `main` と release ブランチの smoke の後に 6 つのサイトの応答を読み、[SECURITY](../../../SECURITY.md#stack-findings) が受け入れていない発見があれば失敗します。攻撃は送りません、[#30](https://github.com/chrysaor/jaypay-rs/issues/30) |
| 不審に見える取引を保留する | Planned | [#241](https://github.com/chrysaor/jaypay-rs/issues/241) |
| カードのデータを扱う | Not Implemented | カード番号はシステムに入りません。[#237](https://github.com/chrysaor/jaypay-rs/issues/237) が PCI DSS 環境の練習としてカードでのチャージを計画しています |

## 目標アーキテクチャ

- AWS の環境が NetworkPolicy を実際に適用します。[#202](https://github.com/chrysaor/jaypay-rs/issues/202)
- 提案の段階で、決まっていないもの: service mesh によるサービス間の相互 TLS([#306](https://github.com/chrysaor/jaypay-rs/issues/306))、サービス別のデータベースのロールと Kafka の認証([#19](https://github.com/chrysaor/jaypay-rs/issues/19))、PCI DSS に従うカードの環境([#237](https://github.com/chrysaor/jaypay-rs/issues/237))。

## 変遷

| リリース | 変更 | 記録 |
| --- | --- | --- |
| 0.10.0 | membership-service がメールアドレスを封印 | [0009](../../decisions/archive/0.10.0/0009-membership-service-seals-emails-with-aes-gcm.md) |
| 0.11.0 | cargo-deny が Rust の依存を検査 | [0021](../../decisions/archive/0.11.0/0021-cargo-deny-checks-the-rust-dependencies.md) |
| 0.13.0 | クラスター外のデータベースに検証付きの TLS で接続し、GitHub Actions が短命の資格で Terraform を適用 | [0037](../../decisions/archive/0.13.0/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md)、[0038](../../decisions/archive/0.13.0/0038-github-actions-applies-terraform-with-short-lived-credentials-after-an-approval.md) |
| 0.14.0 | External Secrets Operator が Secret を埋め、会員・キー・口座を誰が変えたかを記録 | [0040](../../decisions/archive/0.14.0/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md)、[0069](../../decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) |
| 0.15.0 | サービスが service account のトークンで名前を証明 | [0076](../../decisions/archive/0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) |
| 0.15.0 | お金の操作が金額に応じて承認を待ち、API サーバーがすべての pod を確認 | [0077](../../decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md)、[0097](../../decisions/archive/0.15.0/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md) |
| 0.19.0 | npm がインストールスクリプトを実行せず、イメージが出所の証明を持ち、ZAP が動いているスタックのサイトをスキャン | [0131](../../decisions/archive/0.19.0/0131-npm-runs-no-install-script-and-waits-for-a-new-release.md)、[0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md)、[0145](../../decisions/archive/0.19.0/0145-the-zap-baseline-scan-fails-on-every-finding-it-does-not-accept-with-a-reason.md) |
| 0.20.0 | pod を作るときに Kyverno がイメージの出所の証明を確認し、AWS の環境が規則に反した pod を拒否 | [0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md)、[0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) |
| 0.21.0 | money-service が何も所有しないロールで接続し、マイグレーションがサービスより先に実行される | [0194](../../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md)、[0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |

## 次のステップ

- [#30](https://github.com/chrysaor/jaypay-rs/issues/30): 動いているスタックを攻撃するスキャン。
- [#202](https://github.com/chrysaor/jaypay-rs/issues/202): AWS のネットワークの規則。
- [#479](https://github.com/chrysaor/jaypay-rs/issues/479): 毎日のスキャンの開いている検出。
- [#19](https://github.com/chrysaor/jaypay-rs/issues/19)、[#306](https://github.com/chrysaor/jaypay-rs/issues/306): サービス間の信頼。
