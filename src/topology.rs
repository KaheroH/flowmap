//! The app's declared layout: columns of nodes, and which `tracing` targets belong to each node.
//!
//! Columns read left to right in the direction data flows. A node owns every target that starts
//! with one of its prefixes (longest prefix wins). Spans that carry a `peer` field add an edge to
//! the node whose id equals the peer, creating it in the externals column if it isn't declared.

#[derive(Clone, Debug)]
pub struct NodeSpec {
    pub id: String,
    pub label: String,
    pub prefixes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ColumnSpec {
    pub title: String,
    pub nodes: Vec<NodeSpec>,
}

#[derive(Clone, Debug)]
pub struct Topology {
    pub app: String,
    pub columns: Vec<ColumnSpec>,
    /// Column that peers not declared anywhere are added to. Created on first use.
    pub externals: String,
    /// Column for events with no matching prefix and no enclosing span. Created on first use.
    pub other: String,
}

impl Topology {
    pub fn new(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            columns: Vec::new(),
            externals: "External".into(),
            other: "Other".into(),
        }
    }

    /// Start a new column. Following `node` calls add to it.
    pub fn column(mut self, title: impl Into<String>) -> Self {
        self.columns.push(ColumnSpec { title: title.into(), nodes: Vec::new() });
        self
    }

    /// Add a node to the last column. `prefixes` are `tracing` targets (module paths) it owns.
    /// A node with no prefixes only receives traffic as a `peer`.
    pub fn node(mut self, id: impl Into<String>, label: impl Into<String>, prefixes: &[&str]) -> Self {
        if self.columns.is_empty() {
            self.columns.push(ColumnSpec { title: String::new(), nodes: Vec::new() });
        }
        let col = self.columns.last_mut().expect("column pushed above");
        col.nodes.push(NodeSpec {
            id: id.into(),
            label: label.into(),
            prefixes: prefixes.iter().map(|p| (*p).to_string()).collect(),
        });
        self
    }

    /// Name of the column undeclared peers go into (default "External").
    pub fn externals(mut self, title: impl Into<String>) -> Self {
        self.externals = title.into();
        self
    }
}
