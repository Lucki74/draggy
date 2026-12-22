//! The ranked map. Files are nodes; a file that uses a name another file defines points at it. PageRank over that
//! graph, leaning towards the files and names the conversation is about, says which definitions matter most, and the
//! map lists them file by file until the token budget runs out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use crate::index::{RepoIndex, Result, identifier_parts, symbol};

/// Characters per token, the usual rough measure.
const CHARS_PER_TOKEN: usize = 4;
const DAMPING: f64 = 0.85;
const ITERATIONS: usize = 30;

/// What the map should lean towards.
#[derive(Debug, Default, Clone)]
pub struct Focus {
    /// Files in the conversation: open, mentioned or just edited. Paths relative to the root.
    pub files: Vec<String>,
    /// Free text, such as the user's request: names in it count for more.
    pub text: String,
}

impl RepoIndex {
    /// The ranked map in about `budget` tokens.
    pub fn map(&self, focus: &Focus, budget: usize) -> Result<String> {
        self.ensure_fresh()?;
        let (defs, refs) = {
            let conn = self
                .conn
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let defs = conn
                .prepare("SELECT path, name, kind, line, sig FROM defs")?
                .query_map([], symbol)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let refs = conn
                .prepare("SELECT path, name, count FROM refs")?
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            (defs, refs)
        };
        if defs.is_empty() {
            return Ok(String::new());
        }
        let words = mentioned(&focus.text);
        let focused: HashSet<&str> = focus
            .files
            .iter()
            .map(|path| path.trim_start_matches("./"))
            .collect();

        let mut files: Vec<&str> = defs
            .iter()
            .map(|def| def.path.as_str())
            .chain(refs.iter().map(|r| r.0.as_str()))
            .collect();
        files.sort_unstable();
        files.dedup();
        let node: HashMap<&str, usize> = files
            .iter()
            .enumerate()
            .map(|(index, path)| (*path, index))
            .collect();

        let mut definers: HashMap<&str, Vec<usize>> = HashMap::new();
        for def in &defs {
            let at = node[def.path.as_str()];
            let list = definers.entry(def.name.as_str()).or_default();
            if !list.contains(&at) {
                list.push(at);
            }
        }

        // Edges (from, to, name, weight).
        let mut edges: Vec<(usize, usize, &str, f64)> = Vec::new();
        for (path, name, count) in &refs {
            let Some(targets) = definers.get(name.as_str()) else {
                continue;
            };
            let from = node[path.as_str()];
            let mut weight = (*count as f64).sqrt();
            if words.contains(&name.to_lowercase()) {
                weight *= 10.0;
            }
            if name.len() < 3 || name.starts_with('_') {
                weight *= 0.1;
            }
            if targets.len() > 5 {
                weight *= 0.1;
            }
            if focused.contains(path.as_str()) {
                weight *= 5.0;
            }
            for &to in targets {
                if to != from {
                    edges.push((from, to, name.as_str(), weight / targets.len() as f64));
                }
            }
        }

        // Personalization: focus files and files whose path names a word of the request.
        let mut personal = vec![0.0; files.len()];
        for (index, path) in files.iter().enumerate() {
            let lower = path.to_lowercase();
            if focused.contains(path) {
                personal[index] += 1.0;
            }
            if words
                .iter()
                .any(|word| word.len() > 3 && lower.contains(word.as_str()))
            {
                personal[index] += 0.5;
            }
        }
        let total: f64 = personal.iter().sum();
        if total == 0.0 {
            personal.fill(1.0 / files.len() as f64);
        } else {
            personal.iter_mut().for_each(|value| *value /= total);
        }

        let rank = pagerank(files.len(), &edges, &personal);

        // A definition's rank is the rank that flows to it along the edges that use it, plus a little of its
        // file's own so a definition nobody calls yet still has an order.
        let mut out_weight = vec![0.0; files.len()];
        for (from, _, _, weight) in &edges {
            out_weight[*from] += weight;
        }
        let mut score: HashMap<(usize, &str), f64> = HashMap::new();
        for (from, to, name, weight) in &edges {
            *score.entry((*to, name)).or_default() += rank[*from] * weight / out_weight[*from];
        }
        let mut ranked: Vec<(f64, &crate::index::Symbol)> = defs
            .iter()
            .map(|def| {
                let at = node[def.path.as_str()];
                let mut value =
                    score.get(&(at, def.name.as_str())).copied().unwrap_or(0.0) + rank[at] * 0.01;
                if words.contains(&def.name.to_lowercase()) {
                    value *= 4.0;
                }
                (value, def)
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.path.cmp(&b.1.path))
                .then_with(|| a.1.line.cmp(&b.1.line))
        });

        Ok(render(&ranked, budget.max(64) * CHARS_PER_TOKEN))
    }
}

/// Lower-case words of `text`, identifiers split into their parts as well as whole.
fn mentioned(text: &str) -> HashSet<String> {
    let mut words = HashSet::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| word.len() > 1)
    {
        words.insert(word.to_lowercase());
        for part in identifier_parts(word) {
            if part.len() > 2 {
                words.insert(part);
            }
        }
    }
    words
}

fn pagerank(nodes: usize, edges: &[(usize, usize, &str, f64)], personal: &[f64]) -> Vec<f64> {
    let mut out_weight = vec![0.0; nodes];
    for (from, _, _, weight) in edges {
        out_weight[*from] += weight;
    }
    let mut rank = personal.to_vec();
    for _ in 0..ITERATIONS {
        let dangling: f64 = (0..nodes)
            .filter(|&node| out_weight[node] == 0.0)
            .map(|node| rank[node])
            .sum();
        let mut next: Vec<f64> = personal
            .iter()
            .map(|share| (1.0 - DAMPING + DAMPING * dangling) * share)
            .collect();
        for (from, to, _, weight) in edges {
            next[*to] += DAMPING * rank[*from] * weight / out_weight[*from];
        }
        rank = next;
    }
    rank
}

/// The best definitions grouped by file, files in the order of their best definition, cut at `max_chars`. A file
/// enters whole or not at all, up to its first dozen definitions.
fn render(ranked: &[(f64, &crate::index::Symbol)], max_chars: usize) -> String {
    let mut order: Vec<&str> = Vec::new();
    let mut by_file: HashMap<&str, BTreeMap<u32, &crate::index::Symbol>> = HashMap::new();
    for (_, def) in ranked {
        let entry = by_file.entry(def.path.as_str()).or_insert_with(|| {
            order.push(def.path.as_str());
            BTreeMap::new()
        });
        if entry.len() < 12 {
            entry.insert(def.line, def);
        }
    }
    let mut out = String::new();
    for path in order {
        let mut block = format!("{path}:\n");
        for (line, def) in &by_file[path] {
            let text = if def.signature.is_empty() {
                format!("{} {}", def.kind, def.name)
            } else {
                def.signature.clone()
            };
            let _ = writeln!(block, "{line:>5}│ {text}");
        }
        if out.len() + block.len() > max_chars {
            if out.is_empty() {
                // Even the first file is too long: show what fits of it.
                let cut: String = block
                    .lines()
                    .take_while({
                        let mut used = 0;
                        move |line| {
                            used += line.len() + 1;
                            used <= max_chars
                        }
                    })
                    .map(|line| format!("{line}\n"))
                    .collect();
                out.push_str(&cut);
            }
            continue;
        }
        out.push_str(&block);
    }
    out
}
