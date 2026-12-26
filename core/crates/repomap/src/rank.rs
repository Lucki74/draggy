//! The ranked map. Files are nodes; a file that uses a name another file defines points at it. PageRank over that
//! graph, leaning towards the files and names the conversation is about, says which definitions matter most, and the
//! map lists them file by file until the token budget runs out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use crate::index::{RepoIndex, Result, Symbol, identifier_parts, symbol};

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

        let mut graph = Graph::new(
            files.len(),
            defs.iter()
                .map(|def| (def.name.as_str(), node[def.path.as_str()])),
        );
        for (path, name, count) in &refs {
            let definer_count = graph.definer_count(name);
            if definer_count == 0 {
                continue;
            }
            let from = node[path.as_str()];
            let mut weight = (*count as f64).sqrt();
            if words.contains(&name.to_lowercase()) {
                weight *= 10.0;
            }
            if name.len() < 3 || name.starts_with('_') {
                weight *= 0.1;
            }
            if definer_count > 5 {
                weight *= 0.1;
            }
            if focused.contains(path.as_str()) {
                weight *= 5.0;
            }
            graph.add_use(name, from, weight);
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

        let rank = graph.pagerank(&personal);
        let score = graph.scores(&rank);
        let ranked = rank_definitions(&defs, &node, &words, &rank, &score);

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

/// One name: the files that define it and the files that use it. Every use points at every other definer, so rank
/// passes through one sum per name; an edge per pair ran out of memory on names like `new`.
#[derive(Default)]
struct Hub {
    /// Sorted, without duplicates.
    definers: Vec<usize>,
    /// The weight each definer's own uses give every other definer, in the order of `definers`.
    own_weights: Vec<f64>,
    /// Files that use the name without defining it, and the weight they give each definer.
    outside: Vec<(usize, f64)>,
}

impl Hub {
    fn is_used(&self) -> bool {
        !self.outside.is_empty() || self.own_weights.iter().any(|weight| *weight > 0.0)
    }
}

struct Graph<'a> {
    /// Ordered by name, so the sums and the map they lead to do not depend on hash order.
    hubs: BTreeMap<&'a str, Hub>,
    out_weight: Vec<f64>,
}

impl<'a> Graph<'a> {
    fn new(nodes: usize, definitions: impl Iterator<Item = (&'a str, usize)>) -> Self {
        let mut hubs: BTreeMap<&str, Hub> = BTreeMap::new();
        for (name, file) in definitions {
            hubs.entry(name).or_default().definers.push(file);
        }
        for hub in hubs.values_mut() {
            hub.definers.sort_unstable();
            hub.definers.dedup();
            hub.own_weights = vec![0.0; hub.definers.len()];
        }
        Self {
            hubs,
            out_weight: vec![0.0; nodes],
        }
    }

    fn definer_count(&self, name: &str) -> usize {
        self.hubs.get(name).map_or(0, |hub| hub.definers.len())
    }

    /// Splits `weight` evenly over the definers of `name`. The share of `from` itself is dropped.
    fn add_use(&mut self, name: &str, from: usize, weight: f64) {
        let Some(hub) = self.hubs.get_mut(name) else {
            return;
        };
        let share = weight / hub.definers.len() as f64;
        let mut reached = hub.definers.len();
        if let Ok(slot) = hub.definers.binary_search(&from) {
            hub.own_weights[slot] += share;
            reached -= 1;
        } else {
            hub.outside.push((from, share));
        }
        self.out_weight[from] += share * reached as f64;
    }

    fn pagerank(&self, personal: &[f64]) -> Vec<f64> {
        // Most names are never used outside their own definition, and every round would visit them for nothing.
        let used: Vec<&Hub> = self.hubs.values().filter(|hub| hub.is_used()).collect();
        let mut rank = personal.to_vec();
        for _ in 0..ITERATIONS {
            let dangling: f64 = rank
                .iter()
                .zip(&self.out_weight)
                .filter(|(_, out_weight)| **out_weight == 0.0)
                .map(|(value, _)| value)
                .sum();
            let mut next: Vec<f64> = personal
                .iter()
                .map(|share| (1.0 - DAMPING + DAMPING * dangling) * share)
                .collect();
            for hub in &used {
                self.for_each_inflow(hub, &rank, |file, inflow| next[file] += DAMPING * inflow);
            }
            rank = next;
        }
        rank
    }

    /// The rank that flows to each definition along the uses of its name.
    fn scores(&self, rank: &[f64]) -> HashMap<(usize, &'a str), f64> {
        let mut score = HashMap::new();
        for (name, hub) in self.hubs.iter().filter(|(_, hub)| hub.is_used()) {
            self.for_each_inflow(hub, rank, |file, inflow| {
                score.insert((file, *name), inflow);
            });
        }
        score
    }

    /// Calls `add` with every definer of `hub` and the rank that reaches it from the other files.
    fn for_each_inflow(&self, hub: &Hub, rank: &[f64], mut add: impl FnMut(usize, f64)) {
        let flow = |file: usize, weight: f64| rank[file] * weight / self.out_weight[file];
        let outside: f64 = hub
            .outside
            .iter()
            .map(|(file, weight)| flow(*file, *weight))
            .sum();
        // A lone definer's own uses reach nobody.
        if let [only] = hub.definers[..] {
            add(only, outside);
            return;
        }
        let own_flow = |slot: usize| match hub.own_weights[slot] {
            0.0 => 0.0,
            weight => flow(hub.definers[slot], weight),
        };
        let slots = 0..hub.definers.len();
        let own_total: f64 = slots.clone().map(own_flow).sum();
        for slot in slots.clone() {
            let own = own_flow(slot);
            // Subtracting most of the total would leave rounding noise. Only one definer can hold more than half,
            // so adding up the others for it stays linear.
            let from_others = if own > own_total / 2.0 {
                slots
                    .clone()
                    .filter(|other| *other != slot)
                    .map(own_flow)
                    .sum()
            } else {
                own_total - own
            };
            add(hub.definers[slot], outside + from_others);
        }
    }
}

/// Definitions, best first. A definition's rank is the rank that flows to it along the uses of its name, plus a
/// little of its file's own so a definition nobody calls yet still has an order.
fn rank_definitions<'a>(
    defs: &'a [Symbol],
    node: &HashMap<&str, usize>,
    words: &HashSet<String>,
    rank: &[f64],
    score: &HashMap<(usize, &str), f64>,
) -> Vec<(f64, &'a Symbol)> {
    let mut ranked: Vec<(f64, &Symbol)> = defs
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
    ranked
}

/// The best definitions grouped by file, files in the order of their best definition, cut at `max_chars`. A file
/// enters whole or not at all, up to its first dozen definitions.
fn render(ranked: &[(f64, &Symbol)], max_chars: usize) -> String {
    let mut order: Vec<&str> = Vec::new();
    let mut by_file: HashMap<&str, BTreeMap<u32, &Symbol>> = HashMap::new();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository as the ranking sees it: who defines a name, and who uses it with what weight.
    #[derive(Default)]
    struct Repository {
        files: usize,
        definitions: Vec<(usize, &'static str)>,
        uses: Vec<(usize, &'static str, f64)>,
    }

    const NAMES: [&str; 8] = [
        "new", "from", "default", "Error", "test", "Config", "run", "parse",
    ];

    impl Repository {
        fn graph(&self) -> Graph<'static> {
            let mut graph = Graph::new(
                self.files,
                self.definitions.iter().map(|(file, name)| (*name, *file)),
            );
            for (file, name, weight) in &self.uses {
                graph.add_use(name, *file, *weight);
            }
            graph
        }

        /// The definition the hubs must agree with: one edge per use and definer, except to the file itself.
        fn pairwise(&self, personal: &[f64]) -> (Vec<f64>, HashMap<(usize, &'static str), f64>) {
            let mut edges = Vec::new();
            for (from, name, weight) in &self.uses {
                let definers: HashSet<usize> = self
                    .definitions
                    .iter()
                    .filter(|(_, defined)| defined == name)
                    .map(|(file, _)| *file)
                    .collect();
                for to in &definers {
                    if to != from {
                        edges.push((*from, *to, *name, weight / definers.len() as f64));
                    }
                }
            }
            let mut out_weight = vec![0.0; self.files];
            for (from, _, _, weight) in &edges {
                out_weight[*from] += weight;
            }
            let mut rank = personal.to_vec();
            for _ in 0..ITERATIONS {
                let dangling: f64 = (0..self.files)
                    .filter(|&file| out_weight[file] == 0.0)
                    .map(|file| rank[file])
                    .sum();
                let mut next: Vec<f64> = personal
                    .iter()
                    .map(|share| (1.0 - DAMPING + DAMPING * dangling) * share)
                    .collect();
                for (from, to, _, weight) in &edges {
                    next[*to] += DAMPING * rank[*from] * weight / out_weight[*from];
                }
                rank = next;
            }
            let mut score: HashMap<(usize, &str), f64> = HashMap::new();
            for (from, to, name, weight) in &edges {
                *score.entry((*to, *name)).or_default() += rank[*from] * weight / out_weight[*from];
            }
            (rank, score)
        }

        fn assert_matches_pairwise(&self, personal: &[f64]) {
            let graph = self.graph();
            let rank = graph.pagerank(personal);
            let score = graph.scores(&rank);
            let (expected_rank, expected_score) = self.pairwise(personal);
            for (actual, expected) in rank.iter().zip(&expected_rank) {
                assert_close(*actual, *expected);
            }
            assert_close(rank.iter().sum(), 1.0);
            for definition in &self.definitions {
                assert_close(
                    score.get(definition).copied().unwrap_or(0.0),
                    expected_score.get(definition).copied().unwrap_or(0.0),
                );
            }

            let defs: Vec<Symbol> = self
                .definitions
                .iter()
                .enumerate()
                .map(|(index, (file, name))| Symbol {
                    path: format!("{file:04}.rs"),
                    name: (*name).to_owned(),
                    kind: "fn".to_owned(),
                    line: index as u32 + 1,
                    signature: String::new(),
                })
                .collect();
            let paths: Vec<String> = (0..self.files)
                .map(|file| format!("{file:04}.rs"))
                .collect();
            let node: HashMap<&str, usize> = paths
                .iter()
                .enumerate()
                .map(|(file, path)| (path.as_str(), file))
                .collect();
            let words = HashSet::from(["config".to_owned()]);
            let ranked = rank_definitions(&defs, &node, &words, &rank, &score);
            let expected = rank_definitions(&defs, &node, &words, &expected_rank, &expected_score);
            let expected_value: HashMap<u32, f64> = expected
                .iter()
                .map(|(value, def)| (def.line, *value))
                .collect();
            // Definitions may trade places only where the pairwise values tie up to rounding.
            for ((_, actual), (value, _)) in ranked.iter().zip(&expected) {
                assert_close(expected_value[&actual.line], *value);
            }
        }
    }

    #[track_caller]
    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 1e-12 * expected.abs(),
            "{actual:e} is not {expected:e}"
        );
    }

    /// SplitMix64: the same repositories on every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut mixed = self.0;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((mixed ^ (mixed >> 31)) % limit as u64) as usize
        }
    }

    fn uniform(files: usize) -> Vec<f64> {
        vec![1.0 / files as f64; files]
    }

    #[test]
    fn hubs_match_pairwise_edges_on_random_repositories() {
        let mut random = Random(7);
        for round in 0..600 {
            let files = 1 + random.below(40);
            // From no uses at all to several per file, so sparse, dense and disconnected graphs all come up.
            let definition_count = 1 + random.below(files * 3);
            let use_count = random.below(files * [1, 3, 8][round % 3]);
            let repository = Repository {
                files,
                definitions: (0..definition_count)
                    .map(|_| (random.below(files), NAMES[random.below(NAMES.len())]))
                    .collect(),
                uses: (0..use_count)
                    .map(|_| {
                        // Weights span the factors `map` applies, to provoke cancellation.
                        let factor = [0.01, 1.0, 50.0, 1e9][random.below(4)];
                        let weight = ((1 + random.below(30)) as f64).sqrt() * factor;
                        (
                            random.below(files),
                            NAMES[random.below(NAMES.len())],
                            weight,
                        )
                    })
                    .collect(),
            };
            repository.assert_matches_pairwise(&uniform(files));
            let mut focused = vec![0.0; files];
            focused[random.below(files)] = 1.0;
            repository.assert_matches_pairwise(&focused);
        }
    }

    #[test]
    fn hubs_match_pairwise_edges_on_edge_cases() {
        let no_uses = Repository {
            files: 3,
            definitions: vec![(0, "new"), (1, "new")],
            uses: vec![],
        };
        let only_its_own_use = Repository {
            files: 3,
            definitions: vec![(0, "run")],
            uses: vec![(0, "run", 4.0)],
        };
        let every_definer_uses_it = Repository {
            files: 4,
            definitions: vec![(0, "new"), (1, "new"), (2, "new")],
            uses: vec![(0, "new", 1.0), (1, "new", 2.0), (2, "new", 3.0)],
        };
        let repeated_rows = Repository {
            files: 3,
            definitions: vec![(0, "new"), (0, "new"), (1, "new")],
            uses: vec![
                (0, "new", 1.0),
                (0, "new", 2.0),
                (2, "new", 1.0),
                (2, "new", 5.0),
            ],
        };
        let disconnected = Repository {
            files: 5,
            definitions: vec![(0, "run"), (2, "parse")],
            uses: vec![(1, "run", 1.0), (3, "parse", 2.0), (3, "missing", 9.0)],
        };
        for repository in [
            no_uses,
            only_its_own_use,
            every_definer_uses_it,
            repeated_rows,
            disconnected,
        ] {
            repository.assert_matches_pairwise(&uniform(repository.files));
            let mut focused = vec![0.0; repository.files];
            focused[0] = 1.0;
            repository.assert_matches_pairwise(&focused);
        }
    }

    #[test]
    fn a_lone_use_of_its_own_name_leaves_the_file_dangling() {
        let repository = Repository {
            files: 2,
            definitions: vec![(0, "run")],
            uses: vec![(0, "run", 4.0)],
        };
        let graph = repository.graph();
        assert_eq!(graph.out_weight, [0.0, 0.0]);
        assert_eq!(graph.scores(&graph.pagerank(&uniform(2)))[&(0, "run")], 0.0);
    }

    /// One edge per pair would be 3 billion edges here, over 100 GB.
    #[test]
    fn a_name_shared_by_every_file_stays_linear() {
        let definer_count = 50_000;
        let files = definer_count + 10_000;
        let repository = Repository {
            files,
            definitions: (0..definer_count).map(|file| (file, "new")).collect(),
            uses: (0..files).map(|file| (file, "new", 1.0)).collect(),
        };
        let graph = repository.graph();
        let rank = graph.pagerank(&uniform(files));
        assert!((rank.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(rank[..definer_count].iter().all(|value| *value == rank[0]));
        assert!(rank[definer_count..].iter().all(|value| *value < rank[0]));
        // All rank that leaves a file arrives at a definition.
        let arrived: f64 = graph.scores(&rank).values().sum();
        assert!((arrived - 1.0).abs() < 1e-9);
    }
}
