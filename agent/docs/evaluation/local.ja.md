# ローカルのマニュアル検索

[開発用の質問](questions/manual.ja.md) · [English](local.en.md) · [Japanese](local.ja.md) · [Korean](local.ko.md)

言語と対象者別に検索します。利用者向けの別表現、強調記号と出典リンクを除き、見出しを残します。FAQ の先頭126トークン、各節内で16トークンずつ重ねた80トークンの窓、見出しを毎回付けて126トークン以内に文をまとめる方式を比較します。長い文は新しいチャンクに収まる長さで分割します。特殊トークン2個を含む上限は128です。

各質問に正解の節を一つ設定します。Rust が節ごとの最大コサイン類似度で並べ、同点なら ID 順とします。Recall@K は上位 K 節で正解を見つけた割合、MRR は章全体での初出順位の逆数の平均です。容量は文書ベクトルごとに float32 を384個だけ数えます。下表は e21f0d2d のマニュアルでの測定です。FAQ の末尾が切れたのは英語17件、日本語23件、韓国語20件です。韓国語ではどちらの分割方法も上位5件の正解数が FAQ より5件増えました。構造別は63ベクトル、固定窓は99でした。

```text
language method questions recall@3 recall@5 MRR vector_bytes
en faq 126 0.9603 0.9841 0.8344 64512
en structure 126 0.9524 0.9841 0.8268 90624
en window 126 0.9524 0.9921 0.8312 141312
ja faq 126 0.8889 0.9365 0.7589 64512
ja structure 126 0.8492 0.9286 0.7447 107520
ja window 126 0.8333 0.9206 0.7005 156672
ko faq 126 0.7143 0.8175 0.5894 64512
ko structure 126 0.7381 0.8571 0.6160 96768
ko window 126 0.7381 0.8571 0.5812 152064
```

合成した378問は42の意図を3表現、3言語で扱います。互いに関連があり、独立したリリース評価には使えません。各言語末尾の3例は情報不足、権限確認後の照会、拒否を表し、検索指標から除きます。高い類似度で操作を許可することはできません。生成、権限判定、実際のツール実行は評価しません。

別の質問では同じ節の異なる事実を扱うことがあります。ID だけでは古い内容を検出できないため、毎回同じチェックアウトから両方のベクトルを作り直します。

## ローカルでの実行

Python 3.12 に numpy 2.5.5、onnxruntime 1.32.0、tokenizers 1.0.1 を用意します。[モデルの固定版](https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2/tree/e8f8c211226b894fcb81acc59f3b34ba3efd5f42) の tokenizer.json と onnx/model_qint8_arm64.onnx をリポジトリ外の同じ場所に置き、後者を model.onnx に改名します。任意の Python アダプターが両方を検証し、CPU 出力を平均して単位長に正規化します。この環境を PATH に設定しルートで実行します。失敗時は途中結果を破棄します。CI の Rust テストにはモデルが不要です。

```sh
set -o pipefail
MODEL_DIR=/path/to/assets make -s knowledge-vectors | make -s knowledge-benchmark
```
