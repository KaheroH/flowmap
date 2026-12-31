//! Shared state the layer writes and the view reads: nodes, edges, per-second counters and a
//! bounded ring of records (events plus span open/close).

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use chrono::{DateTime, Local};
use tracing::Level;

use crate::topology::Topology;

/// Seconds of per-second history kept per node and edge.
pub const HISTORY_SECS: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Event,
    SpanOpen,
    SpanClose { busy: Duration },
}

#[derive(Debug)]
pub struct Record {
    pub seq: u64,
    pub at: DateTime<Local>,
    pub mono: Instant,
    pub level: Level,
    pub kind: Kind,
    pub node: usize,
    pub target: &'static str,
    /// Span name for span records, empty for events.
    pub name: &'static str,
    pub message: String,
    /// `key=value` pairs, space separated, in declaration order.
    pub fields: String,
    pub trace: Option<Arc<str>>,
    /// Number of enclosing spans.
    pub depth: u16,
}

/// Per-second counters in a ring of `HISTORY_SECS` buckets.
#[derive(Clone, Debug)]
pub struct Series {
    buckets: Vec<[u32; 3]>,
    head: u64,
}

pub const LINES: usize = 0;
pub const WARNS: usize = 1;
pub const ERRORS: usize = 2;

impl Series {
    fn new() -> Self {
        Self { buckets: vec![[0; 3]; HISTORY_SECS], head: 0 }
    }

    fn advance(&mut self, now: u64) {
        if now <= self.head {
            return;
        }
        let gap = (now - self.head).min(HISTORY_SECS as u64);
        for s in (now + 1 - gap)..=now {
            self.buckets[(s % HISTORY_SECS as u64) as usize] = [0; 3];
        }
        self.head = now;
    }

    fn add(&mut self, now: u64, slot: usize) {
        self.advance(now);
        self.buckets[(now % HISTORY_SECS as u64) as usize][slot] += 1;
    }

    /// Sum of `slot` over the last `secs` seconds ending at `now`.
    pub fn sum(&self, now: u64, secs: usize, slot: usize) -> u64 {
        self.last(now, secs, slot).iter().sum()
    }

    /// The last `secs` buckets of `slot`, oldest first, ending at `now`.
    pub fn last(&self, now: u64, secs: usize, slot: usize) -> Vec<u64> {
        let secs = secs.min(HISTORY_SECS);
        (0..secs as u64)
            .rev()
            .map(|back| {
                let s = now.saturating_sub(back);
                if now < back || s + (HISTORY_SECS as u64) <= self.head || s > self.head {
                    0
                } else {
                    u64::from(self.buckets[(s % HISTORY_SECS as u64) as usize][slot])
                }
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub column: usize,
    pub prefixes: Vec<String>,
    pub series: Series,
    pub total: u64,
    pub last_seen: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub series: Series,
    pub total: u64,
}

#[derive(Debug)]
pub struct Inner {
    pub app: String,
    pub columns: Vec<String>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    edge_index: HashMap<(usize, usize), usize>,
    pub records: VecDeque<Arc<Record>>,
    pub capacity: usize,
    pub dropped: u64,
    pub seq: u64,
    pub started: Instant,
    externals: String,
    other: String,
}

impl Inner {
    fn new(topology: &Topology, capacity: usize) -> Self {
        let mut s = Self {
            app: topology.app.clone(),
            columns: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            edge_index: HashMap::new(),
            records: VecDeque::with_capacity(capacity.min(4096)),
            capacity,
            dropped: 0,
            seq: 0,
            started: Instant::now(),
            externals: topology.externals.clone(),
            other: topology.other.clone(),
        };
        for col in &topology.columns {
            let c = s.columns.len();
            s.columns.push(col.title.clone());
            for n in &col.nodes {
                s.push_node(&n.id, &n.label, c, n.prefixes.clone());
            }
        }
        s
    }

    fn push_node(&mut self, id: &str, label: &str, column: usize, prefixes: Vec<String>) -> usize {
        self.nodes.push(Node {
            id: id.to_string(),
            label: label.to_string(),
            column,
            prefixes,
            series: Series::new(),
            total: 0,
            last_seen: None,
        });
        self.nodes.len() - 1
    }

    fn column_named(&mut self, title: &str) -> usize {
        match self.columns.iter().position(|c| c == title) {
            Some(i) => i,
            None => {
                self.columns.push(title.to_string());
                self.columns.len() - 1
            }
        }
    }

    /// Seconds since start, the bucket clock.
    pub fn now_sec(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// The node owning `target` by longest declared prefix.
    pub fn node_for_target(&self, target: &str) -> Option<usize> {
        let mut best: Option<(usize, usize)> = None;
        for (i, n) in self.nodes.iter().enumerate() {
            for p in &n.prefixes {
                let hit = target == p
                    || (target.starts_with(p.as_str()) && target[p.len()..].starts_with("::"));
                if hit && best.is_none_or(|(_, len)| p.len() > len) {
                    best = Some((i, p.len()));
                }
            }
        }
        best.map(|(i, _)| i)
    }

    /// A node for a target nothing claims: one per crate, in the "Other" column.
    pub fn fallback_node(&mut self, target: &str) -> usize {
        let krate = target.split("::").next().unwrap_or(target);
        if let Some(i) = self.nodes.iter().position(|n| n.id == krate) {
            return i;
        }
        let col = self.column_named(&self.other.clone());
        self.push_node(krate, krate, col, vec![krate.to_string()])
    }

    /// The node for a `peer` field value, created in the externals column if undeclared.
    pub fn peer_node(&mut self, peer: &str) -> usize {
        if let Some(i) = self.nodes.iter().position(|n| n.id == peer) {
            return i;
        }
        let col = self.column_named(&self.externals.clone());
        self.push_node(peer, peer, col, Vec::new())
    }

    pub fn touch_edge(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let now = self.now_sec();
        let i = match self.edge_index.get(&(from, to)) {
            Some(&i) => i,
            None => {
                self.edges.push(Edge { from, to, series: Series::new(), total: 0 });
                self.edge_index.insert((from, to), self.edges.len() - 1);
                self.edges.len() - 1
            }
        };
        let e = &mut self.edges[i];
        e.series.add(now, LINES);
        e.total += 1;
    }

    /// Count activity on a node that has no records of its own (a peer).
    pub fn bump(&mut self, node: usize) {
        let now = self.now_sec();
        let n = &mut self.nodes[node];
        n.series.add(now, LINES);
        n.total += 1;
        n.last_seen = Some(Instant::now());
    }

    pub fn push(&mut self, mut rec: Record) {
        let now = self.now_sec();
        let node = &mut self.nodes[rec.node];
        node.series.add(now, LINES);
        if rec.kind == Kind::Event {
            if rec.level == Level::WARN {
                node.series.add(now, WARNS);
            } else if rec.level == Level::ERROR {
                node.series.add(now, ERRORS);
            }
        }
        node.total += 1;
        node.last_seen = Some(rec.mono);
        self.seq += 1;
        rec.seq = self.seq;
        if self.records.len() >= self.capacity {
            self.records.pop_front();
            self.dropped += 1;
        }
        self.records.push_back(Arc::new(rec));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Idle,
    Ok,
    Warn,
    Error,
}

impl Node {
    /// From the last five minutes: any error, any warning, any activity, or nothing ever.
    pub fn health(&self, now: u64) -> Health {
        if self.series.sum(now, HISTORY_SECS, ERRORS) > 0 {
            Health::Error
        } else if self.series.sum(now, HISTORY_SECS, WARNS) > 0 {
            Health::Warn
        } else if self.total > 0 {
            Health::Ok
        } else {
            Health::Idle
        }
    }
}

/// A warning or error event, as a footer shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub at: DateTime<Local>,
    pub level: Level,
    /// The message, then its fields.
    pub text: String,
}

/// Cloneable handle to the shared state. Cheap to clone.
#[derive(Clone)]
pub struct Flow {
    pub(crate) inner: Arc<Mutex<Inner>>,
}

impl Flow {
    pub fn new(topology: &Topology, capacity: usize) -> Self {
        Self { inner: Arc::new(Mutex::new(Inner::new(topology, capacity))) }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The newest WARN or ERROR event no older than `max_age`, for a footer's status line.
    pub fn latest_problem(&self, max_age: Duration) -> Option<Problem> {
        let g = self.lock();
        g.records
            .iter()
            .rev()
            .take_while(|r| r.mono.elapsed() <= max_age)
            .find(|r| r.kind == Kind::Event && r.level <= Level::WARN)
            .map(|r| Problem {
                at: r.at,
                level: r.level,
                text: if r.fields.is_empty() { r.message.clone() } else { format!("{} {}", r.message, r.fields) },
            })
    }

    /// Node counts by health, for a status bar: (ok, warn, error).
    pub fn health_counts(&self) -> (usize, usize, usize) {
        let g = self.lock();
        let now = g.now_sec();
        g.nodes.iter().fold((0, 0, 0), |(o, w, e), n| match n.health(now) {
            Health::Ok => (o + 1, w, e),
            Health::Warn => (o, w + 1, e),
            Health::Error => (o, w, e + 1),
            Health::Idle => (o, w, e),
        })
    }
}
