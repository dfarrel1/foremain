//! The forecast behind a move (design 51.7): the work left in every node,
//! the waits predicted on its coupled edges, and what a move does to them.
//! Every draw is made once, so the runs with and without a move differ only
//! by the move.

use std::collections::{BTreeMap, BTreeSet};

use super::{Delivery, Input};
use crate::coupling::{SubKind, Substrate, Wait};
use crate::dist::Rng;
use crate::forecast::SEED;

/// Passes of one forecast.
pub const SAMPLES: usize = 1000;

/// The standard normal's 90th percentile.
const Z90: f64 = 1.281_551_565_544_6;
/// The longest one draw may take (a year, seconds).
const MAX_DRAW: f64 = 3.2e7;

/// Work left in a node, seconds, without waits: a log-normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Length {
    /// Median.
    pub p50: f64,
    /// 90th percentile; the median when the length is fixed.
    pub p90: f64,
}

impl Length {
    fn at(&self, z: f64) -> f64 {
        if self.p50 <= 0.0 {
            return 0.0;
        }
        let sigma = (self.p90 / self.p50).max(1.0).ln() / Z90;
        (self.p50 * (sigma * z).exp()).min(MAX_DRAW)
    }

    /// The log-normal of one block.
    fn of_block(w: &Wait) -> Length {
        Length {
            p50: (w.p10_h * w.p90_h).sqrt() * 3600.0,
            p90: w.p90_h * 3600.0,
        }
    }
}

/// What a wait is on.
#[derive(Debug)]
enum On<'a> {
    Node(usize),
    Queue(&'a Substrate),
}

/// One predicted wait: who waits, on what, and how long in each pass.
#[derive(Debug)]
struct Waiting<'a> {
    node: usize,
    on: On<'a>,
    secs: Vec<f64>,
}

/// What a move changes.
#[derive(Debug, Default)]
pub struct Variant {
    /// Waits that no longer happen.
    pub ends: BTreeSet<usize>,
    /// Waits given, within each program, to the least critical first.
    pub reorder: BTreeSet<usize>,
    /// Nodes that finish with the last of them.
    pub together: Vec<String>,
    /// Nodes that each finish no earlier than the one before.
    pub merge_in_order: Vec<String>,
    /// Nodes that each start after the one before.
    pub one_by_one: Vec<String>,
    /// Nodes that wait for the next of set points this far apart, seconds.
    pub batch: Option<(Vec<String>, f64)>,
}

/// The draws, and the finish as it stands.
pub struct Sim<'a> {
    input: &'a Input<'a>,
    ids: Vec<&'a str>,
    idx: BTreeMap<&'a str, usize>,
    deps: Vec<Vec<usize>>,
    /// Each node's own work, per pass.
    work: Vec<Vec<f64>>,
    /// Where in a batch interval each node finishes, per pass.
    phase: Vec<Vec<f64>>,
    waits: Vec<Waiting<'a>>,
    /// Median work from each node's start to the end of the longest chain
    /// that depends on it.
    ahead: Vec<f64>,
    stands: BTreeMap<String, Finish>,
    resamples: Resamples,
}

/// How often the draws are resampled for the interval of a change.
const RESAMPLES: usize = 400;

/// One program's finish in every draw, seconds from now.
pub(super) struct Finish {
    draws: Vec<f64>,
    /// The draws' indices, the earliest finish first.
    order: Vec<usize>,
}

impl Finish {
    pub fn new(draws: Vec<f64>) -> Finish {
        let mut order: Vec<usize> = (0..draws.len()).collect();
        order.sort_by(|a, b| draws[*a].total_cmp(&draws[*b]));
        Finish { draws, order }
    }

    /// P50 and P90 in hours, each draw counted this many times. The counts
    /// sum to the number of draws.
    fn at(&self, times: impl Fn(usize) -> usize) -> (f64, f64) {
        let n = self.draws.len();
        let (mut seen, mut p50) = (0, None);
        for &i in &self.order {
            seen += times(i);
            if seen > n / 2 {
                p50.get_or_insert(self.draws[i]);
            }
            if seen > n * 9 / 10 {
                return (
                    p50.unwrap_or(self.draws[i]) / 3600.0,
                    self.draws[i] / 3600.0,
                );
            }
        }
        (0.0, 0.0)
    }
}

/// Resamples of the draws, as how many times each one is taken. Both runs
/// of a comparison are read from the same resample, so what they share
/// cancels: a delay in every draw is a delay in every resample.
pub(super) struct Resamples(Vec<Vec<usize>>);

impl Resamples {
    pub fn new(rng: &mut Rng) -> Resamples {
        let one = |_| {
            let mut times = vec![0; SAMPLES];
            for _ in 0..SAMPLES {
                // Below SAMPLES, so it fits.
                #[allow(clippy::cast_possible_truncation)]
                let i = (rng.next_u64() % SAMPLES as u64) as usize;
                times[i] += 1;
            }
            times
        };
        Resamples((0..RESAMPLES).map(one).collect())
    }

    /// The finish with a move against the finish as it stands.
    pub fn compare(&self, program: &str, now: &Finish, with: &Finish) -> Delivery {
        let (mut p50, mut p90): (Vec<f64>, Vec<f64>) = self
            .0
            .iter()
            .map(|times| {
                let (a, b) = (now.at(|i| times[i]), with.at(|i| times[i]));
                (b.0 - a.0, b.1 - a.1)
            })
            .unzip();
        let middle = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            let cut = v.len() / 40;
            (v[cut], v[v.len() - 1 - cut])
        };
        Delivery {
            program: program.to_owned(),
            now_h: now.at(|_| 1),
            with_h: with.at(|_| 1),
            p50_change_h: middle(&mut p50),
            p90_change_h: middle(&mut p90),
        }
    }
}

impl<'a> Sim<'a> {
    pub fn new(input: &'a Input<'a>) -> Result<Sim<'a>, String> {
        let ids: Vec<&str> = input.graph.nodes.iter().map(|n| n.id.as_str()).collect();
        let idx: BTreeMap<&str, usize> = ids.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        let deps: Vec<Vec<usize>> = input
            .graph
            .nodes
            .iter()
            .map(|n| {
                n.depends_on
                    .iter()
                    .filter_map(|d| idx.get(d.as_str()).copied())
                    .collect()
            })
            .collect();
        let mut rng = Rng::new(SEED);
        let work = ids
            .iter()
            .map(|id| {
                // A done node has no length.
                let len = input.lengths.get(*id).copied();
                (0..SAMPLES)
                    .map(|_| len.map_or(0.0, |l| l.at(rng.normal())))
                    .collect()
            })
            .collect();
        let phase = ids
            .iter()
            .map(|_| (0..SAMPLES).map(|_| rng.uniform()).collect())
            .collect();
        let mut sim = Sim {
            input,
            ahead: ahead(input, &ids, &deps)?,
            waits: waits(input, &idx, &mut rng),
            resamples: Resamples::new(&mut rng),
            ids,
            idx,
            deps,
            work,
            phase,
            stands: BTreeMap::new(),
        };
        sim.stands = sim.run(&Variant::default())?;
        Ok(sim)
    }

    /// The waits on a queue substrate.
    pub fn waits_on(&self, s: &Substrate) -> BTreeSet<usize> {
        self.which(|w| matches!(w.on, On::Queue(q) if q == s))
    }

    /// The waits of two nodes on each other.
    pub fn waits_between(&self, a: &str, b: &str) -> BTreeSet<usize> {
        let (Some(&a), Some(&b)) = (self.idx.get(a), self.idx.get(b)) else {
            return BTreeSet::new();
        };
        self.which(
            |w| matches!(w.on, On::Node(o) if (w.node, o) == (a, b) || (w.node, o) == (b, a)),
        )
    }

    fn which(&self, f: impl Fn(&Waiting<'_>) -> bool) -> BTreeSet<usize> {
        let of = self.waits.iter().enumerate().filter(|(_, w)| f(w));
        of.map(|(i, _)| i).collect()
    }

    /// Whether `b` depends on `a`, through any number of nodes.
    pub fn is_before(&self, a: &str, b: &str) -> bool {
        let (Some(&a), Some(&b)) = (self.idx.get(a), self.idx.get(b)) else {
            return false;
        };
        let (mut todo, mut seen) = (self.deps[b].clone(), BTreeSet::new());
        while let Some(d) = todo.pop() {
            if d == a {
                return true;
            }
            if seen.insert(d) {
                todo.extend(&self.deps[d]);
            }
        }
        false
    }

    /// The order wanted, changed only where a dependency requires it.
    pub fn linear(&self, wanted: &[String]) -> Vec<String> {
        let mut left = wanted.to_vec();
        let mut out = Vec::with_capacity(left.len());
        while !left.is_empty() {
            let free = left
                .iter()
                .position(|b| !left.iter().any(|a| self.is_before(a, b)));
            // The graph has no cycle, so one is always free.
            out.push(left.remove(free.unwrap_or(0)));
        }
        out
    }

    /// The finish of every program with one of these nodes, as it stands
    /// and with the move.
    pub fn compare(&self, v: &Variant, nodes: &[&str]) -> Result<Vec<Delivery>, String> {
        let with = self.run(v)?;
        let touched: BTreeSet<&String> = nodes
            .iter()
            .filter_map(|id| self.input.programs.get(*id))
            .collect();
        Ok(touched
            .into_iter()
            .filter_map(|p| {
                let now = self.stands.get(p)?;
                Some(self.resamples.compare(p, now, with.get(p)?))
            })
            .collect())
    }

    fn at(&self, ids: &[String]) -> Vec<usize> {
        ids.iter()
            .filter_map(|id| self.idx.get(id.as_str()).copied())
            .collect()
    }

    /// Each program's finish in every draw.
    fn run(&self, v: &Variant) -> Result<BTreeMap<String, Finish>, String> {
        let together = self.at(&v.together);
        let start_after = pairs(&self.at(&v.one_by_one));
        let merge_after = pairs(&self.at(&v.merge_in_order));
        let batch = v.batch.as_ref().map(|(ids, every)| (self.at(ids), *every));
        // What must be finished before a node starts: a node that depends on
        // one of `together` waits for them all.
        let starts: Vec<BTreeSet<usize>> = (0..self.ids.len())
            .map(|i| {
                let mut d: BTreeSet<usize> = self.deps[i].iter().copied().collect();
                if d.iter().any(|x| together.contains(x)) {
                    d.extend(&together);
                }
                d.extend(start_after.get(&i));
                d
            })
            .collect();
        let order = topo(&starts, &merge_after)?;
        let ends = self.ends_of_programs();
        let mut finishes: Vec<Vec<f64>> = vec![Vec::with_capacity(SAMPLES); ends.len()];
        let mut fin = vec![0.0f64; self.ids.len()];
        for s in 0..SAMPLES {
            let mut wait = vec![0.0f64; self.ids.len()];
            for (i, w) in self.waits.iter().enumerate() {
                if !v.ends.contains(&i) && !v.reorder.contains(&i) {
                    wait[w.node] += w.secs[s];
                }
            }
            self.reordered(&v.reorder, s, &mut wait);
            if let Some((ids, every)) = &batch {
                for &i in ids {
                    wait[i] += self.phase[i][s] * every;
                }
            }
            for &i in &order {
                let start = starts[i].iter().map(|&d| fin[d]).fold(0.0, f64::max);
                fin[i] = start + self.work[i][s] + wait[i];
                if let Some(&first) = merge_after.get(&i) {
                    fin[i] = fin[i].max(fin[first]);
                }
            }
            let last = together.iter().map(|&i| fin[i]).fold(0.0, f64::max);
            for (p, (_, nodes)) in ends.iter().enumerate() {
                let of = |i: &usize| if together.contains(i) { last } else { fin[*i] };
                finishes[p].push(nodes.iter().map(of).fold(0.0, f64::max));
            }
        }
        Ok(ends
            .into_iter()
            .zip(finishes)
            .map(|((name, _), f)| (name, Finish::new(f)))
            .collect())
    }

    /// Each program and the nodes whose finish is its finish.
    fn ends_of_programs(&self) -> Vec<(String, Vec<usize>)> {
        let mut by: BTreeMap<&String, Vec<usize>> = BTreeMap::new();
        for (i, id) in self.ids.iter().enumerate() {
            if let Some(p) = self.input.programs.get(*id) {
                by.entry(p).or_default().push(i);
            }
        }
        by.into_iter()
            .map(|(p, all)| {
                let goal = self
                    .input
                    .goals
                    .get(p)
                    .and_then(|g| self.idx.get(g.as_str()));
                (p.clone(), goal.map_or(all, |g| vec![*g]))
            })
            .collect()
    }

    /// Within each program, the shortest of these waits goes to the node
    /// with the most work still behind it.
    fn reordered(&self, which: &BTreeSet<usize>, s: usize, wait: &mut [f64]) {
        let mut by: BTreeMap<Option<&String>, Vec<usize>> = BTreeMap::new();
        for &i in which {
            let id = self.ids[self.waits[i].node];
            by.entry(self.input.programs.get(id)).or_default().push(i);
        }
        for group in by.into_values() {
            let mut secs: Vec<f64> = group.iter().map(|&i| self.waits[i].secs[s]).collect();
            secs.sort_by(f64::total_cmp);
            let mut nodes: Vec<usize> = group.iter().map(|&i| self.waits[i].node).collect();
            nodes.sort_by(|a, b| self.ahead[*b].total_cmp(&self.ahead[*a]));
            for (n, w) in nodes.into_iter().zip(secs) {
                wait[n] += w;
            }
        }
    }
}

fn ahead(input: &Input<'_>, ids: &[&str], deps: &[Vec<usize>]) -> Result<Vec<f64>, String> {
    let starts: Vec<BTreeSet<usize>> = deps.iter().map(|d| d.iter().copied().collect()).collect();
    let mut after = vec![0.0f64; ids.len()];
    for i in topo(&starts, &BTreeMap::new())?.into_iter().rev() {
        after[i] += input.lengths.get(ids[i]).map_or(0.0, |l| l.p50);
        for &d in &deps[i] {
            after[d] = after[d].max(after[i]);
        }
    }
    Ok(after)
}

/// Each node after the one before it.
fn pairs(order: &[usize]) -> BTreeMap<usize, usize> {
    order.windows(2).map(|w| (w[1], w[0])).collect()
}

/// An order in which everything a node waits for comes first. A validated
/// graph and an order from `linear` have one; without one it is an error,
/// since the keeper runs this.
pub(super) fn topo(
    starts: &[BTreeSet<usize>],
    merge_after: &BTreeMap<usize, usize>,
) -> Result<Vec<usize>, String> {
    let mut out = Vec::with_capacity(starts.len());
    let mut placed = vec![false; starts.len()];
    while out.len() < starts.len() {
        let before = out.len();
        for i in 0..starts.len() {
            let ready = starts[i]
                .iter()
                .chain(merge_after.get(&i))
                .all(|&d| placed[d]);
            if !placed[i] && ready {
                placed[i] = true;
                out.push(i);
            }
        }
        if out.len() == before {
            return Err("the nodes wait for each other in a cycle".to_owned());
        }
    }
    Ok(out)
}

/// The predicted waits of every coupled edge. Those between nodes that
/// share nothing known are left out: no move changes them.
fn waits<'a>(input: &'a Input<'a>, idx: &BTreeMap<&str, usize>, rng: &mut Rng) -> Vec<Waiting<'a>> {
    let mut draw = |p: f64, w: &Wait| -> Vec<f64> {
        let len = Length::of_block(w);
        (0..SAMPLES)
            .map(|_| {
                let (u, z) = (rng.uniform(), rng.normal());
                if u < p { len.at(z) } else { 0.0 }
            })
            .collect()
    };
    let mut out = Vec::new();
    for e in &input.prediction.pairs {
        if e.parts.iter().all(|p| p.kind == SubKind::None) {
            continue;
        }
        let (Some(&a), Some(&b)) = (idx.get(e.a.as_str()), idx.get(e.b.as_str())) else {
            continue;
        };
        for (node, other, p) in [(a, b, e.p_ab), (b, a, e.p_ba)] {
            out.push(Waiting {
                node,
                on: On::Node(other),
                secs: draw(p, &e.wait),
            });
        }
    }
    for q in &input.prediction.queues {
        let Some(&node) = idx.get(q.node.as_str()) else {
            continue;
        };
        out.push(Waiting {
            node,
            on: On::Queue(&q.substrate),
            secs: draw(q.p_block, &q.wait),
        });
    }
    out
}
