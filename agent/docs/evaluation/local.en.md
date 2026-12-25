# Local manual retrieval

[Development questions](questions/manual.en.md) · [English](local.en.md) · [Japanese](local.ja.md) · [Korean](local.ko.md)

Search within each language and audience. Remove the extra customer question variants, Markdown emphasis and source links. Keep the heading. Compare one vector per FAQ (first 126 content tokens), 80-token windows overlapping by 16 inside each FAQ, and sentence groups packed under the repeated title up to 126 tokens. Split an oversized sentence at the remaining capacity of a fresh chunk. The two special tokens bring the input limit to 128.

One relevant section per question. Rust sorts the maximum cosine per section, breaking ties by ID. Recall@K counts a hit in the first K unique sections. MRR uses the entire chapter. Storage counts only 384 float32 values per document vector. The sample below uses the manual at e21f0d2d. FAQ truncation affected 17 English, 23 Japanese and 20 Korean sections. For Korean, both split methods recovered five more cases at five than FAQ retrieval. The structure method used 63 vectors against 99 windows.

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

These 378 synthetic cases include 42 intents in three forms and three languages. They are correlated and not a release benchmark. The final three cases per language label missing knowledge, authorized lookup and denial. They stay outside the retrieval metrics. A high score cannot authorize an action. No generator, model of permissions or live tool is evaluated.

Alternate questions can target another fact in the same section. Recreate both sets of vectors from one checkout on every run. Matching IDs cannot detect stale content.

## Run locally

Use Python 3.12 with numpy 2.5.5, onnxruntime 1.32.0 and tokenizers 1.0.1. From the pinned [model revision](https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2/tree/e8f8c211226b894fcb81acc59f3b34ba3efd5f42), place tokenizer.json and onnx/model_qint8_arm64.onnx (renamed model.onnx) together outside the repository. The optional Python adapter verifies both files, mean pools the CPU output and normalizes to unit length. Run both commands from the root with that environment on PATH. Discard partial output on failure. CI runs the Rust fixture and scoring tests without model assets.

```sh
set -o pipefail
MODEL_DIR=/path/to/assets make -s knowledge-vectors | make -s knowledge-benchmark
```
