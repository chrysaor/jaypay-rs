# Choosing a unit of evidence

English · [日本語](chunking.ja.md) · [Korean](chunking.ko.md)

## Proposal for the first embedding experiment

The [current exercise](retrieval.en.md) looks up identifiers in sections. The experiment below would split approved text into chunks before creating document vectors. A sentence boundary is a possible cut. The operational decision determines whether the cut is safe.

In the [wallet state table](../../../docs/flow-states.md#review-of-a-top-up-of-wallet-service), the instruction to check with the bank again is in a different cell from the condition UNKNOWN. The next sentence explains the 409 result. Embedding the instruction alone loses both facts. A nearby CONFLICT row requires a different response. Treat the two rows as separate examples and keep the [procedure](../../../docs/runbooks/wallet-top-ups.md#a-top-up-waits-for-a-person) available as supporting evidence.

## Build the chunks

1. Parse the approved Markdown into headings, paragraphs, lists and tables. Carry the heading path and field names into the text. Give each table row its column names. Keep a condition, its exceptions, the permitted action and stop conditions together. Keep one FAQ question with its verified answer or linked evidence.
2. Split a long section at the next smaller block, then at sentence boundaries. Count tokens with the selected tokenizer. If an indivisible rule exceeds the input limit, hold it for editing. Never silently truncate a warning. Never combine different audiences or revisions.
3. Store the source ID, revision, section, row key, access policy, content hash and splitter version. Link children to their parent. Index the approved text and retain the source for citations. On update, stage changed chunks and retire obsolete IDs. Recheck authorization before expanding a parent or showing a result.

## Compare boundary algorithms

- Fixed windows give predictable sizes. With a 300-token window and 30-token overlap, successive starts are 270 tokens apart. Overlap duplicates text and cannot guarantee that a rule stays intact.
- Structural splitting respects headings and tables. Try this first for wallet procedures. Review changes to table headers and long exceptions.
- Semantic splitting embeds adjacent groups of sentences, compares their distance and cuts at large changes. It costs extra work during ingestion and may group opposite rules that use similar words. Try it on long narrative material.
- Hierarchical retrieval searches short children and returns a larger parent for context. Count the tokens after expansion and deduplicate repeated parents.

For the controlled comparison, supply identical pre-split files to both stores, one per chunk. Select no further chunking for the Bedrock source and verify the returned units. Evaluate native [Bedrock chunking](https://docs.aws.amazon.com/bedrock/latest/userguide/kb-chunking.html) separately. Check [S3 Vectors metadata limits](https://docs.aws.amazon.com/AmazonS3/latest/userguide/s3-vectors-bedrock-kb.html) before adding parent links. See the [experiment plan](../evaluation/experiments.en.md).
