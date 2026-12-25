use std::collections::HashSet;

pub struct Score {
    pub precision: f64,
    pub recall: f64,
    pub reciprocal_rank: f64,
    pub ndcg: f64,
    pub complete: bool,
}

fn discount(rank: usize) -> f64 {
    1.0 / (rank as f64 + 1.0).log2()
}

pub fn ranked(expected: &[&str], hits: &[&str], k: usize) -> Option<Score> {
    if k == 0 || expected.is_empty() {
        return None;
    }
    let mut missing: HashSet<_> = expected.iter().copied().collect();
    let total = missing.len();
    let mut reciprocal_rank = 0.0;
    let mut gain = 0.0;
    for (index, &hit) in hits.iter().take(k).enumerate() {
        if missing.remove(hit) {
            let rank = index + 1;
            if reciprocal_rank == 0.0 {
                reciprocal_rank = 1.0 / rank as f64;
            }
            gain += discount(rank);
        }
    }
    let ideal: f64 = (1..=total.min(k)).map(discount).sum();
    let found = (total - missing.len()) as f64;
    Some(Score {
        precision: found / k as f64,
        recall: found / total as f64,
        reciprocal_rank,
        ndcg: gain / ideal,
        complete: missing.is_empty(),
    })
}

pub fn reranked(candidates: &[&str], output: &[&str]) -> bool {
    let mut available: HashSet<_> = candidates.iter().copied().collect();
    output.iter().all(|&hit| available.remove(hit))
}

pub struct Outcome<'a> {
    pub facts: &'a [&'a str],
    pub citations: &'a [&'a str],
    pub tools: &'a [&'a str],
    pub abstained: bool,
}

fn same_set(left: &[&str], right: &[&str]) -> bool {
    left.iter().collect::<HashSet<_>>() == right.iter().collect::<HashSet<_>>()
}

impl Outcome<'_> {
    pub fn matches(&self, expected: &Self) -> bool {
        self.abstained == expected.abstained
            && self.tools == expected.tools
            && same_set(self.facts, expected.facts)
            && same_set(self.citations, expected.citations)
    }
}
