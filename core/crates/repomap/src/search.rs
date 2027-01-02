//! Code search: BM25 over definition names and over the text of every file in chunks, the two lists fused with
//! reciprocal rank. When an embedding model is at hand the fused candidates are ranked again by meaning and that
//! order joins the fusion.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use crate::index::{RepoIndex, Result, clip, identifier_parts};

/// Turns texts into vectors. The app passes its library embedder; without one, search is lexical only.
pub trait Embedder: Send + Sync {
    /// One vector per text, or `None` when the model cannot run right now.
    fn embed(&self, texts: &[String]) -> Option<Vec<Vec<f32>>>;
}

/// One search result: a place in a file and the line that matched.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    /// `function`, `class`, ... for a definition; empty for a line of text.
    pub kind: String,
    pub text: String,
    pub score: f64,
}

const CANDIDATES: usize = 60;
/// The usual constant of reciprocal rank fusion.
const RRF_K: f64 = 60.0;

impl RepoIndex {
    /// The places that best match `query`, at most `limit`.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        embedder: Option<&dyn Embedder>,
    ) -> Result<Vec<Hit>> {
        self.ensure_fresh()?;
        let terms = terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let expression = terms
            .iter()
            .map(|term| format!("\"{term}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let (symbols, lines) = {
            let conn = self
                .conn
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let symbols: Vec<Hit> = conn
                .prepare(
                    "SELECT d.path, d.line, d.kind, d.sig, d.name FROM defs_fts f
                     JOIN defs d ON d.path = f.path AND d.line = f.line
                     WHERE defs_fts MATCH ?1 ORDER BY bm25(defs_fts) LIMIT ?2",
                )?
                .query_map(params![expression, CANDIDATES as i64], |row| {
                    let signature: String = row.get(3)?;
                    let name: String = row.get(4)?;
                    Ok(Hit {
                        path: row.get(0)?,
                        line: row.get(1)?,
                        kind: row.get(2)?,
                        text: if signature.is_empty() {
                            name
                        } else {
                            signature
                        },
                        score: 0.0,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let lines: Vec<Hit> = conn
                .prepare(
                    "SELECT path, line, text FROM chunks_fts WHERE chunks_fts MATCH ?1
                     ORDER BY bm25(chunks_fts) LIMIT ?2",
                )?
                .query_map(params![expression, CANDIDATES as i64], |row| {
                    let start: u32 = row.get(1)?;
                    let text: String = row.get(2)?;
                    let (offset, line) = best_line(&text, &terms);
                    Ok(Hit {
                        path: row.get(0)?,
                        line: start + offset,
                        kind: String::new(),
                        text: line,
                        score: 0.0,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            (symbols, lines)
        };

        let mut lists = vec![symbols, lines];
        let fused = fuse(&lists, CANDIDATES);
        if let Some(embedder) = embedder
            && let Some(ranked) = by_meaning(embedder, query, &fused)
        {
            lists.push(ranked);
        }
        let mut hits = fuse(&lists, limit);
        hits.iter_mut()
            .for_each(|hit| hit.text = clip(hit.text.trim(), 200));
        Ok(hits)
    }
}

/// The search terms of a query: its words and the parts of its identifiers, lower case, quotes stripped.
fn terms(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
    {
        let mut push = |term: String| {
            if !term.is_empty() && !out.contains(&term) {
                out.push(term);
            }
        };
        push(word.to_lowercase());
        for part in identifier_parts(word) {
            if part.len() > 1 {
                push(part);
            }
        }
    }
    out.truncate(16);
    out
}

/// The line of a chunk with the most query terms on it, and its offset in the chunk.
fn best_line(chunk: &str, terms: &[String]) -> (u32, String) {
    chunk
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let lower = line.to_lowercase();
            (
                terms
                    .iter()
                    .filter(|term| lower.contains(term.as_str()))
                    .count(),
                index,
                line,
            )
        })
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))
        .map(|(_, index, line)| (index as u32, line.to_owned()))
        .unwrap_or_default()
}

/// Reciprocal rank fusion of ranked lists, a place counted once per list at its best rank. Hits within a few lines of
/// each other in the same file are the same place, but every definition is a place of its own.
fn fuse(lists: &[Vec<Hit>], limit: usize) -> Vec<Hit> {
    let defined: HashSet<(&str, u32)> = lists
        .iter()
        .flatten()
        .filter(|hit| !hit.kind.is_empty())
        .map(|hit| (hit.path.as_str(), hit.line))
        .collect();
    let place = |hit: &Hit| {
        let block = hit.line / 8 * 8;
        let definition = (block..block + 8)
            .filter(|line| defined.contains(&(hit.path.as_str(), *line)))
            .min_by_key(|line| line.abs_diff(hit.line));
        (hit.path.clone(), definition.unwrap_or(block))
    };
    let mut scores: HashMap<(String, u32), (f64, Hit)> = HashMap::new();
    for list in lists {
        let mut seen = HashSet::new();
        for (rank, hit) in list.iter().enumerate() {
            let key = place(hit);
            if !seen.insert(key.clone()) {
                continue;
            }
            let entry = scores.entry(key).or_insert_with(|| (0.0, hit.clone()));
            entry.0 += 1.0 / (RRF_K + rank as f64 + 1.0);
            // A definition says more than a bare line of text.
            if entry.1.kind.is_empty() && !hit.kind.is_empty() {
                entry.1 = hit.clone();
            }
        }
    }
    let mut hits: Vec<Hit> = scores
        .into_values()
        .map(|(score, mut hit)| {
            hit.score = score;
            hit
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then(a.line.cmp(&b.line))
    });
    hits.truncate(limit);
    hits
}

fn by_meaning(embedder: &dyn Embedder, query: &str, candidates: &[Hit]) -> Option<Vec<Hit>> {
    if candidates.is_empty() {
        return None;
    }
    let mut texts = vec![query.to_owned()];
    texts.extend(
        candidates
            .iter()
            .map(|hit| format!("{} {}", hit.path, hit.text)),
    );
    let vectors = embedder.embed(&texts)?;
    let (question, rest) = vectors.split_first()?;
    if rest.len() != candidates.len() {
        return None;
    }
    let mut scored: Vec<(f32, &Hit)> = rest
        .iter()
        .map(|vector| cosine(question, vector))
        .zip(candidates)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    Some(scored.into_iter().map(|(_, hit)| hit.clone()).collect())
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm =
        a.iter().map(|x| x * x).sum::<f32>().sqrt() * b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 { 0.0 } else { dot / norm }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_terms_include_identifier_parts() {
        assert_eq!(
            terms("parseHeader \"quoted\""),
            ["parseheader", "parse", "header", "quoted"]
        );
        assert!(terms("  ").is_empty());
    }

    #[test]
    fn fusion_rewards_agreement() {
        let hit = |path: &str, line: u32| Hit {
            path: path.into(),
            line,
            kind: String::new(),
            text: String::new(),
            score: 0.0,
        };
        let fused = fuse(
            &[
                vec![hit("a", 1), hit("b", 1)],
                vec![hit("b", 2), hit("c", 1)],
            ],
            10,
        );
        assert_eq!(fused[0].path, "b");
    }

    #[test]
    fn two_definitions_close_together_are_two_places() {
        let hit = |line: u32, kind: &str| Hit {
            path: "a".into(),
            line,
            kind: kind.into(),
            text: String::new(),
            score: 0.0,
        };
        let fused = fuse(
            &[
                vec![hit(1, "function"), hit(5, "function")],
                vec![hit(6, ""), hit(20, ""), hit(21, "")],
            ],
            10,
        );
        let found: Vec<(u32, &str)> = fused
            .iter()
            .map(|hit| (hit.line, hit.kind.as_str()))
            .collect();
        assert_eq!(found, [(5, "function"), (1, "function"), (20, "")]);
    }
}
