//! The `tracing` Layer that feeds the store.
//!
//! Each span gets a `SpanInfo` in its extensions: its node, its trace ID (its own `trace_id`
//! field, else its parent's), its depth and when it opened. A span whose node differs from its
//! parent's adds an edge parent → child. A span with a `peer` field adds an edge to that peer.
//! Events go to the node owning their target, else to the innermost span's node.
//!
//! The layer never emits events itself and holds the store lock only while mutating it, so an
//! app can log from anywhere without re-entering the lock.

use std::{fmt::Write as _, sync::Arc, time::Instant};

use chrono::Local;
use tracing::{
    Event, Level, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record as SpanRecord},
};
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

use crate::store::{Flow, Kind, Record};

/// Field names that carry a trace ID. The first is the convention in my apps.
const TRACE_FIELDS: &[&str] = &["trace_id", "trace"];
/// Field name that names the external system a span talks to.
const PEER_FIELD: &str = "peer";

struct SpanInfo {
    node: usize,
    trace: Option<Arc<str>>,
    depth: u16,
    opened: Instant,
    fields: String,
    level: Level,
}

#[derive(Default)]
struct Fields {
    message: String,
    rest: String,
    trace: Option<String>,
    peer: Option<String>,
}

impl Fields {
    fn put(&mut self, field: &Field, value: String) {
        let name = field.name();
        if name == "message" {
            self.message = value;
            return;
        }
        if TRACE_FIELDS.contains(&name) && self.trace.is_none() {
            self.trace = Some(value.clone());
        }
        if name == PEER_FIELD {
            self.peer = Some(value.clone());
        }
        if !self.rest.is_empty() {
            self.rest.push(' ');
        }
        let _ = write!(self.rest, "{name}={value}");
    }
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, value.to_string());
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let s = format!("{value:?}");
        // `%x` on a string-ish value arrives here already Display-formatted; `?x` on a String is
        // quoted. Strip the quotes so trace IDs compare equal either way.
        let s = match s.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            Some(inner) if field.name() != "message" => inner.to_string(),
            _ => s,
        };
        self.put(field, s);
    }
}

pub struct FlowLayer {
    flow: Flow,
}

impl FlowLayer {
    pub(crate) fn new(flow: Flow) -> Self {
        Self { flow }
    }
}

impl<S> Layer<S> for FlowLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let meta = span.metadata();
        let mut f = Fields::default();
        attrs.record(&mut f);

        let parent = span.parent();
        let (p_node, p_trace, p_depth) = match parent.as_ref() {
            Some(p) => match p.extensions().get::<SpanInfo>() {
                Some(pi) => (Some(pi.node), pi.trace.clone(), pi.depth + 1),
                None => (None, None, 1),
            },
            None => (None, None, 0),
        };
        let trace: Option<Arc<str>> = f.trace.as_deref().map(Arc::from).or(p_trace);

        let mut g = self.flow.lock();
        let node = g
            .node_for_target(meta.target())
            .or(p_node)
            .unwrap_or_else(|| g.fallback_node(meta.target()));
        if let Some(p) = p_node {
            g.touch_edge(p, node);
        }
        if let Some(peer) = f.peer.as_deref() {
            let pn = g.peer_node(peer);
            g.touch_edge(node, pn);
            // A peer has no events of its own: its rate is the spans sent to it.
            g.bump(pn);
        }
        let opened = Instant::now();
        g.push(Record {
            seq: 0,
            at: Local::now(),
            mono: opened,
            level: *meta.level(),
            kind: Kind::SpanOpen,
            node,
            target: meta.target(),
            name: meta.name(),
            message: String::new(),
            fields: f.rest.clone(),
            trace: trace.clone(),
            depth: p_depth,
        });
        drop(g);

        span.extensions_mut().insert(SpanInfo {
            node,
            trace,
            depth: p_depth,
            opened,
            fields: f.rest,
            level: *meta.level(),
        });
    }

    fn on_record(&self, id: &Id, values: &SpanRecord<'_>, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let mut f = Fields::default();
        values.record(&mut f);
        let mut ext = span.extensions_mut();
        if let Some(info) = ext.get_mut::<SpanInfo>() {
            if info.trace.is_none() {
                info.trace = f.trace.as_deref().map(Arc::from);
            }
            if !f.rest.is_empty() {
                if !info.fields.is_empty() {
                    info.fields.push(' ');
                }
                info.fields.push_str(&f.rest);
            }
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut f = Fields::default();
        event.record(&mut f);

        let (s_node, s_trace, depth) = match ctx.event_span(event) {
            Some(s) => match s.extensions().get::<SpanInfo>() {
                Some(si) => (Some(si.node), si.trace.clone(), si.depth + 1),
                None => (None, None, 1),
            },
            None => (None, None, 0),
        };
        let trace = f.trace.as_deref().map(Arc::from).or(s_trace);

        let mut g = self.flow.lock();
        let node = g
            .node_for_target(meta.target())
            .or(s_node)
            .unwrap_or_else(|| g.fallback_node(meta.target()));
        g.push(Record {
            seq: 0,
            at: Local::now(),
            mono: Instant::now(),
            level: *meta.level(),
            kind: Kind::Event,
            node,
            target: meta.target(),
            name: "",
            message: f.message,
            fields: f.rest,
            trace,
            depth,
        });
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else { return };
        let meta = span.metadata();
        let ext = span.extensions();
        let Some(info) = ext.get::<SpanInfo>() else { return };
        let now = Instant::now();
        let rec = Record {
            seq: 0,
            at: Local::now(),
            mono: now,
            level: info.level,
            kind: Kind::SpanClose { busy: now.duration_since(info.opened) },
            node: info.node,
            target: meta.target(),
            name: meta.name(),
            message: String::new(),
            fields: info.fields.clone(),
            trace: info.trace.clone(),
            depth: info.depth,
        };
        drop(ext);
        self.flow.lock().push(rec);
    }
}
