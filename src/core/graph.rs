//! File dependency graph and personalized PageRank.

use std::collections::HashMap;
use std::sync::Arc;

use petgraph::Direction;
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;

use super::parser::ParsedFile;

pub const DAMPING: f64 = 0.85;
pub const ITERATIONS: usize = 20;
/// Extra personalization weight for a focus file and for its direct neighbours.
const FOCUS_BOOST: f64 = 20.0;
const NEIGHBOUR_BOOST: f64 = 5.0;

/// Directed graph where `A -> B` means file A references a symbol defined in file B.
#[derive(Debug)]
pub struct RepoGraph {
    /// Node weight is the index into the file slice the graph was built from.
    pub graph: DiGraph<usize, f64>,
    /// Per file: symbol name to references from other files, split `1/n` like edges.
    pub inbound_refs: Vec<HashMap<String, f64>>,
}

impl RepoGraph {
    /// Builds the graph. A name defined in `n` files splits each reference's weight `1/n` ways.
    pub fn build(files: &[Arc<ParsedFile>]) -> Self {
        let mut graph = DiGraph::with_capacity(files.len(), files.len() * 4);
        let nodes: Vec<NodeIndex> = (0..files.len()).map(|i| graph.add_node(i)).collect();

        let mut defined_in: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            for s in &f.symbols {
                let list = defined_in.entry(s.name.as_str()).or_default();
                if list.last() != Some(&i) {
                    list.push(i);
                }
            }
        }

        let mut inbound_refs = vec![HashMap::new(); files.len()];
        let mut weights: HashMap<(usize, usize), f64> = HashMap::new();
        for (a, f) in files.iter().enumerate() {
            for id in f.idents.iter().filter(|i| !i.is_definition) {
                let Some(targets) = defined_in.get(id.name.as_str()) else {
                    continue;
                };
                let share = 1.0 / targets.len() as f64;
                for &b in targets.iter().filter(|&&b| b != a) {
                    *weights.entry((a, b)).or_default() += share;
                    *inbound_refs[b].entry(id.name.clone()).or_default() += share;
                }
            }
        }
        let mut edges: Vec<_> = weights.into_iter().collect();
        edges.sort_by_key(|&((a, b), _)| (a, b));
        for ((a, b), w) in edges {
            graph.add_edge(nodes[a], nodes[b], w);
        }
        Self {
            graph,
            inbound_refs,
        }
    }

    /// Personalized PageRank. Scores sum to 1. `focus` holds file indices.
    pub fn rank(&self, focus: &[usize]) -> Vec<f64> {
        let g = &self.graph;
        let n = g.node_count();
        if n == 0 {
            return Vec::new();
        }
        let mut personal = vec![1.0; n];
        for &f in focus.iter().filter(|&&f| f < n) {
            let node = NodeIndex::new(f);
            personal[f] += FOCUS_BOOST;
            for nb in g.neighbors_undirected(node) {
                personal[nb.index()] += NEIGHBOUR_BOOST;
            }
        }
        let total: f64 = personal.iter().sum();
        personal.iter_mut().for_each(|p| *p /= total);

        let out_weight: Vec<f64> = g
            .node_indices()
            .map(|v| g.edges(v).map(|e| *e.weight()).sum())
            .collect();

        let mut rank = personal.clone();
        for _ in 0..ITERATIONS {
            let dangling: f64 = (0..n)
                .filter(|&j| out_weight[j] == 0.0)
                .map(|j| rank[j])
                .sum();
            let next: Vec<f64> = g
                .node_indices()
                .map(|v| {
                    let i = v.index();
                    let inflow: f64 = g
                        .edges_directed(v, Direction::Incoming)
                        .map(|e| {
                            let j = e.source().index();
                            rank[j] * e.weight() / out_weight[j]
                        })
                        .sum();
                    (1.0 - DAMPING) * personal[i] + DAMPING * (inflow + dangling * personal[i])
                })
                .collect();
            rank = next;
        }
        rank
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::language::Lang;
    use crate::core::parser::parse_source;
    use std::path::PathBuf;

    fn file(name: &str, src: &str) -> Arc<ParsedFile> {
        Arc::new(parse_source(PathBuf::from(name), Lang::Rust, src.into()).unwrap())
    }

    #[test]
    fn referenced_file_ranks_highest_and_focus_shifts_rank() {
        let files = vec![
            file("core.rs", "pub struct Core;\n"),
            file("a.rs", "fn a(_: Core) {}\n"),
            file("b.rs", "fn b(_: Core) {}\n"),
            file("c.rs", "fn c() {}\n"),
        ];
        let g = RepoGraph::build(&files);
        assert_eq!(g.graph.edge_count(), 2);
        assert_eq!(g.inbound_refs[0]["Core"], 2.0);

        let r = g.rank(&[]);
        assert!((r.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(r[0] > r[1] && r[0] > r[3]);

        let focused = g.rank(&[3]);
        assert!(focused[3] > r[3]);
    }
}
