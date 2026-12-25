#[path = "support/ranking.rs"]
mod ranking;

use ranking::{Report, sections, vector};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};

const DIM: usize = 384;
const METHODS: [&str; 3] = ["faq", "window", "structure"];
const FORMS: [&str; 3] = ["direct", "alternate", "casual"];

fn main() -> Result<(), &'static str> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|_| "cannot read vectors")?;
    let mut index = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut questions = BTreeMap::new();
    for line in input.lines() {
        let mut fields = line.split('\t');
        let (Some(lang), Some(kind), Some(id), Some(values), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err("expected four tab-separated fields");
        };
        let (audience, _) = id.split_once('-').ok_or("missing audience")?;
        if !seen.insert((lang, kind, id)) {
            return Err("duplicate row");
        }
        if METHODS.contains(&kind) {
            let chunks = ranking::batch(values, DIM)?;
            if kind == "faq" && chunks.len() != 1 {
                return Err("expected one FAQ vector");
            }
            index
                .entry((lang, audience, kind))
                .or_insert_with(Vec::new)
                .extend(chunks.into_iter().map(|v| (id, v)));
        } else if FORMS.contains(&kind) {
            questions.insert((lang, id, kind), vector(values, DIM)?);
        } else {
            return Err("unknown method or form");
        }
    }
    let mut reports = BTreeMap::new();
    let mut expected_questions = 0;
    for lang in ["en", "ja", "ko"] {
        for audience in ["customer", "merchant", "operator"] {
            let path = format!(
                "{}/../../docs/manual/{audience}.{lang}.md",
                env!("CARGO_MANIFEST_DIR")
            );
            let chapter = std::fs::read_to_string(path).map_err(|_| "missing chapter")?;
            let ids: BTreeSet<_> = chapter
                .split("\n## ")
                .skip(1)
                .map(|part| part.split_once(" | ").unwrap().0)
                .collect();
            for method in METHODS {
                let chunks = index
                    .remove(&(lang, audience, method))
                    .ok_or("missing index")?;
                if chunks.iter().map(|c| c.0).collect::<BTreeSet<_>>() != ids {
                    return Err("index does not cover the manual");
                }
                let (report, bytes) = reports
                    .entry((lang, method))
                    .or_insert((Report::default(), 0));
                *bytes += chunks.len() * DIM * size_of::<f32>();
                for &id in &ids {
                    for form in FORMS {
                        let q = questions.get(&(lang, id, form)).ok_or("missing question")?;
                        let hits = sections(q, &chunks);
                        let rank = hits.iter().position(|h| h.0 == id).unwrap() + 1;
                        report.add(rank);
                        let order = hits
                            .iter()
                            .map(|(key, score)| format!("{key}:{score}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        println!("case\t{lang}\t{method}\t{id}\t{form}\t{rank}\t{order}");
                    }
                }
            }
            expected_questions += ids.len() * FORMS.len();
        }
    }
    if questions.len() != expected_questions || !index.is_empty() {
        return Err("unexpected rows");
    }
    println!("language method questions recall@3 recall@5 MRR vector_bytes");
    for ((lang, method), (report, bytes)) in reports {
        let n = report.count as f64;
        println!(
            "{lang} {method} {} {:.4} {:.4} {:.4} {bytes}",
            report.count,
            report.r3 as f64 / n,
            report.r5 as f64 / n,
            report.rr / n
        );
    }
    Ok(())
}
