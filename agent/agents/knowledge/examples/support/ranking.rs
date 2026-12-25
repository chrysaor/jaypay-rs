use std::collections::BTreeMap;

pub fn vector(input: &str, dimension: usize) -> Result<Vec<f32>, &'static str> {
    let values = input
        .split_ascii_whitespace()
        .map(str::parse::<f32>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid number")?;
    let squared: f32 = values.iter().map(|x| x * x).sum();
    if values.len() != dimension || !squared.is_finite() || (squared - 1.).abs() > 0.0001 {
        return Err("expected a unit vector of the configured dimension");
    }
    Ok(values)
}

pub fn sections<'a>(query: &[f32], chunks: &[(&'a str, Vec<f32>)]) -> Vec<(&'a str, f32)> {
    let mut scores = BTreeMap::new();
    for (id, embedding) in chunks {
        assert_eq!(query.len(), embedding.len());
        let similarity: f32 = query.iter().zip(embedding).map(|(a, b)| a * b).sum();
        scores
            .entry(*id)
            .and_modify(|s: &mut f32| *s = s.max(similarity))
            .or_insert(similarity);
    }
    let mut hits: Vec<_> = scores.into_iter().collect();
    hits.sort_by(|a, b| b.1.total_cmp(&a.1));
    hits
}

#[derive(Default)]
pub struct Report {
    pub count: usize,
    pub r3: usize,
    pub r5: usize,
    pub rr: f64,
}

impl Report {
    pub fn add(&mut self, rank: usize) {
        assert!(rank > 0);
        self.count += 1;
        self.r3 += usize::from(rank <= 3);
        self.r5 += usize::from(rank <= 5);
        self.rr += 1. / rank as f64;
    }
}

pub fn batch(input: &str, dimension: usize) -> Result<Vec<Vec<f32>>, &'static str> {
    let (count, rows) = input.split_once(':').ok_or("missing chunk count")?;
    let vectors = rows
        .split(';')
        .map(|row| vector(row, dimension))
        .collect::<Result<Vec<_>, _>>()?;
    if count.parse::<usize>().ok() != Some(vectors.len()) {
        return Err("incomplete chunk batch");
    }
    Ok(vectors)
}
