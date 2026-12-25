# リスク

既知の制限、未解決のもの、そしてそれぞれを閉じる issue を扱います。詳細は[制限](../../limitations.md)、[フローごとの状態](../../flow-states.md#gaps)と[クラスターの状態](../../cluster-state.md#gaps)の Gaps の表、[振り返り](../../retrospectives/README.md)にあります。

## 現在のアーキテクチャ

JayPay は実際のお金で運用するには安全ではありません。銀行は banking-service の中の代役で、どの銀行やカードネットワークともつながっていません。以下は、その点が変わるとしたら最初に問題になるリスクです。

| リスク | 起きること | 追跡している場所 |
| --- | --- | --- |
| PostgreSQL のデータボリュームを複製していない | ボリュームとともにすべての行とすべてのアカウントを失います | [#240](https://github.com/chrysaor/jaypay-rs/issues/240) |
| 発行されたが読まれていないレコードが Kafka のボリュームとともに消える | 読み取りモデルに抜けができ、何も知らせません | [#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| EKS が NetworkPolicy を適用しない | pod が、ポリシーの禁じたサービスに届きます。サービストークンは引き続き拒否します | [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| 規則に反した pod の拒否が AWS でまだ動いていない | それまでは digest のないイメージや root のユーザーがそこで起動することがあります | [#386](https://github.com/chrysaor/jaypay-rs/issues/386) |
| payment-service と remittance-service が負荷の下でメモリの上限に達する | 再起動します | [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| 一つの加盟店への決済がその残高の行を待つ | 毎秒 500 件に追いつきません | [#488](https://github.com/chrysaor/jaypay-rs/issues/488) |
| 照合の仕事が実行のたびにテーブル全体を読む | 元帳が大きくなるほど遅くなり、一度は outbox を止めました | [#457](https://github.com/chrysaor/jaypay-rs/issues/457)、[#465](https://github.com/chrysaor/jaypay-rs/issues/465) |
| フローのステップはベストエフォートで送るだけ | Kafka が落ちている間、Event flow の画面にステップが抜けます。お金はこれに頼りません | [#38](https://github.com/chrysaor/jaypay-rs/issues/38) |
| 加盟店の支払うべき額が受け取る額より多い | 新しい売上を待つだけで、回収や損失処理の操作がありません | [#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| 支払い権限の引き継ぎは元に戻せない | 引き継ぎ後の不具合は前に直し、その前のリリースは再びデプロイしません | [0175](../../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) |
| 停止の前に検査を通った支払いは銀行に届く | 停止は新しい支払いの開始だけを止め、すでに出たものは取り消しません | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| 台帳が証明できない以前の支払いがある決済の返金は人を待つ | 台帳は推測が必要な側には記録せず、支払った人は待ちます | [0177](../../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) |
| payment-service が三つの仕事を受け持っている | 一つを変えると数千行のファイルに触れます | [#483](https://github.com/chrysaor/jaypay-rs/issues/483)、[#506](https://github.com/chrysaor/jaypay-rs/issues/506) |
| リリースの workflow がリリースブランチでしか動かない | 直した内容が次のリリースで初めて実行されます | まだ issue がありません |
| 外部のイメージに開いている検出がある | 毎日のスキャンが失敗します | [#479](https://github.com/chrysaor/jaypay-rs/issues/479) |
| 環境一つ、メンテナー一人 | 本番と同じ場所で試せず、オンコールがありません | まだ issue がありません |

## 評価

| 能力 | 状態 | 根拠と範囲 |
| --- | --- | --- |
| 動いているサービスの制限が書かれている | Implemented | [制限](../../limitations.md)。読み手別、サービス別に書かれています |
| フローが止まりうるすべての状態が、欠けているものとともに並んでいる | Implemented | [フローごとの状態](../../flow-states.md#gaps)の Gaps の表 |
| ボリュームごとに、それとともに何を失うかが書かれている | Verified | 行のないボリュームがあると `docs` ステップが失敗します |
| gate を通り抜けたバグは記録とテストを残す | Implemented | [振り返り](../../retrospectives/README.md) |
| リスクごとに可能性、影響、担当者がある | Not Implemented | 上の表は順位を付けていません |
| スキャンで受け入れた検出には期限がある | Implemented | イメージスキャンの例外には日付が付きます。[SECURITY](../../../SECURITY.md#image-findings) を参照 |

## 目標アーキテクチャ

- 上の表のすべての行に issue があり、issue が閉じられ、その能力を受け持つ視点の文書が Verified と書いたら行を外します。
- 提案の段階で、決まっていないもの: 可能性と影響でリスクに順位を付け、リリースごとに見直すこと。

## 変遷

この視点は、八つの視点の文書を導入するリリースから始まります。それ以前は、制限を[制限](../../limitations.md)と二つの Gaps の表に書いており、その履歴は変更履歴にあります。それより前のものは、ここで組み立て直しません。

## 次のステップ

- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): データ。
- [#202](https://github.com/chrysaor/jaypay-rs/issues/202)、[#386](https://github.com/chrysaor/jaypay-rs/issues/386): AWS のクラスター。
- [#449](https://github.com/chrysaor/jaypay-rs/issues/449)、[#488](https://github.com/chrysaor/jaypay-rs/issues/488)、[#457](https://github.com/chrysaor/jaypay-rs/issues/457)、[#465](https://github.com/chrysaor/jaypay-rs/issues/465): 負荷。
- [#483](https://github.com/chrysaor/jaypay-rs/issues/483)、[#506](https://github.com/chrysaor/jaypay-rs/issues/506): payment-service の大きさ。
