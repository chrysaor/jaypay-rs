# Comparing retrieval and generation

English · [日本語](experiments.ja.md) · [Korean](experiments.ko.md)

## Run the offline evaluation

Run `make knowledge` at the repository root. The [wallet cases](../../agents/knowledge/src/main.rs) exercise the actual literal search in source order. The report averages Precision@2, Recall@2, reciprocal rank and binary nDCG@2 over positive questions, including misses. Precision divides by two even for a shorter list. Each relevant section earns credit once. Duplicate results consume slots. Complete evidence requires every labeled section. Code questions must each retain complete evidence at two. Paraphrases show gaps. Negative cases must return no matches and stay outside the averages.

The [scorer tests](../../agents/knowledge/src/evaluation_tests.rs) use synthetic observations. A reranked list may omit candidates but cannot introduce or repeat them. Compare facts and citations as exact sets, tools in execution order including repetitions, and abstention separately. These checks require labeled observations. They do not infer facts from prose, execute tools or measure a trained reranker. For a new case, label the expected sections independently of search results and keep denied cases separate from answerable ones.

## Establish a baseline

The [exercise](../guides/wallet-review.en.md) measures complete section matches on development questions. The following evaluation is proposed. Freeze a source revision and separate development questions from unseen cases by intent, keeping translations and paraphrases together. Include codes, natural questions without codes, ambiguous fields, conflicting evidence, denied requests and questions with no answer. Score English, Japanese and Korean separately, including questions against English sources.

## Compare one change at a time

1. Keep the model and retrieval settings fixed. Compare the [chunking strategies](../design/chunking.en.md) at the same context token budget. Record duplicate material and missing exceptions.
2. Compare multilingual models with compatible query and document encoders. Within one model, sweep only supported dimensions. [Bedrock lists](https://docs.aws.amazon.com/bedrock/latest/userguide/knowledge-base-supported.html) 256, 512 and 1024 for Titan Text Embeddings V2. Re-embed both sides when changing the model or representation. For unit vectors, inner product equals cosine similarity. Normalize again after shortening when using this identity.
3. Compare exact search with an approximate index. Optionally test short vectors for candidate retrieval and full vectors for reranking. Use prefixes only with models trained for shortening, such as [Matryoshka representations](https://proceedings.neurips.cc/paper_files/paper/2022/hash/c32319f4868da7613d78af9993100e42-Abstract-Conference.html). Measure candidate recall first. Reranking cannot restore a missing candidate.
4. Test keyword fusion and reranking separately. Run the same generator and prompt with reviewer-selected evidence, then retrieved evidence. An error with correct evidence warrants examining the prompt, model or source.

## Score facts as well as documents

For the UNKNOWN question, grade whether the evidence supports holding both resolutions, checking with the bank and explaining REFUND_NOT_SETTLED. One passage may support all three. Compare required facts across chunk boundaries using a reviewer-approved mapping. Count each fact once.

For a fixed set of labeled passages, Precision@K is the relevant share of the first K results, Recall@K is the share of relevant passages recovered, and MRR averages the reciprocal rank of the first relevant result, using zero for a miss. Retrieving one relevant and one irrelevant passage when two are required gives 0.5 for both precision and recall at two. Complete evidence fails. Score abstention separately on unanswerable questions.

Record source, splitter, model, dimension, index, prompt and policy versions, sample counts, latency percentiles, index bytes and cost per correctly resolved case. Check unsupported claims, citations and prohibited advice separately. Use [Bedrock evaluation metrics](https://docs.aws.amazon.com/bedrock/latest/userguide/knowledge-base-evaluation-metrics.html) as a comparison. Have operators review disagreements before changing a release threshold.
