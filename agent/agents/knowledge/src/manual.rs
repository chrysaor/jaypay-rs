use std::io::{self, BufRead};

macro_rules! chapter {
    ($name:literal, $language:literal) => {
        (
            $name,
            $language,
            include_str!(concat!(
                "../../../docs/manual/",
                $name,
                ".",
                $language,
                ".md"
            )),
        )
    };
}

const CHAPTERS: &[(&str, &str, &str)] = &[
    chapter!("customer", "en"),
    chapter!("customer", "ja"),
    chapter!("customer", "ko"),
    chapter!("merchant", "en"),
    chapter!("merchant", "ja"),
    chapter!("merchant", "ko"),
    chapter!("operator", "en"),
    chapter!("operator", "ja"),
    chapter!("operator", "ko"),
];

fn sections(text: &str) -> impl Iterator<Item = &str> {
    text.split("\n## ").skip(1).map(str::trim)
}

fn lookup(line: &str) -> Vec<String> {
    let mut fields = line.trim().splitn(3, ' ');
    let (Some(role), Some(lang), Some(query)) = (fields.next(), fields.next(), fields.next())
    else {
        return vec![];
    };
    let query = query.trim().to_lowercase();
    if !query.chars().any(char::is_alphanumeric) {
        return vec![];
    }
    let Some((_, _, text)) = CHAPTERS.iter().find(|&&(r, l, _)| r == role && l == lang) else {
        return vec![];
    };
    sections(text)
        .filter(|section| section.to_lowercase().contains(&query))
        .map(|section| format!("agent/docs/manual/{role}.{lang}.md\n## {section}"))
        .collect()
}

pub(super) fn run() -> io::Result<()> {
    for line in io::stdin().lock().lines() {
        let matches = lookup(&line?);
        if matches.is_empty() {
            println!("No exact match");
        } else {
            println!("{}", matches.join("\n\n"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_translation_has_the_same_unique_sections_and_local_sources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/manual");
        for group in CHAPTERS.chunks_exact(3) {
            let mut expected = Vec::new();
            for &(role, language, text) in group {
                let mut ids = Vec::new();
                for section in sections(text) {
                    let (id, body) = section.split_once(" | ").unwrap();
                    assert!(id.starts_with(&format!("{role}-")));
                    assert!(!ids.contains(&id), "duplicate {id}");
                    ids.push(id);
                    assert!(body.contains("](../../../"), "{id} {language}");
                    for link in body.split("](../../../").skip(1) {
                        let (path, _) = link.split_once(')').unwrap();
                        assert!(root.join("../../../").join(path).is_file(), "{id} {path}");
                    }
                }
                assert!(!ids.is_empty());
                if language == "en" {
                    expected = ids;
                } else {
                    assert_eq!(ids, expected, "{role} {language}");
                }
            }
        }
    }
}
