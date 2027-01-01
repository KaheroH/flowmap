//! The ratatui view: topology graph on top, the selected node's detail and its logs below.
//! Enter on a log line (or on a node, for its latest warning or error) swaps the logs pane for
//! that record's trace: every span and event sharing its trace ID, in order.
//!
//! Three views share the screen and follow one cursor, the selected node:
//! - graph: every node (scope: everything),
//! - detail: the selected node's aggregates and edges (zoom: one node),
//! - logs / trace: the selected node's records, or one trace (form: raw).
//!
//! Below 100×30 one view shows at a time and Tab moves to the next.
//!
//! Everything works by tap too, for a phone (Termux sends touches as mouse events), when the
//! host passes mouse events to [`FlowView::handle_mouse`]: a tap selects a node, a log line or a
//! trace entry, a second tap on it does what Enter does, the footer's hints are buttons, and the
//! scroll wheel moves the focused pane's cursor.

use std::{collections::HashMap, sync::Arc, time::Instant};

use chrono::Local;
use ratatui::{
    Frame,
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Sparkline},
};
use tracing::Level;

use crate::store::{ERRORS, Edge, Flow, HISTORY_SECS, Health, Kind, LINES, Node, Record, WARNS};

use ::palette::tui::{self as p, chrome};

/// Width and height below which one view shows at a time.
const SMALL_W: u16 = 100;
const SMALL_H: u16 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Graph,
    Logs,
}

/// What a tap at a point hits, recorded as each frame draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Node(usize),
    /// A log line by sequence number, and whether it's the one the cursor is on.
    Log { seq: u64, current: bool },
    /// A trace entry by index, and whether it's the one the cursor is on.
    Trace { index: usize, current: bool },
    /// A footer hint, which does what its key does.
    Key(KeyCode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Graph,
    Detail,
    Logs,
}

struct Snapshot {
    app: String,
    columns: Vec<String>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    records: Vec<Arc<Record>>,
    now: u64,
    dropped: u64,
    taken: Instant,
}

pub struct FlowView {
    flow: Flow,
    selected: usize,
    focus: Focus,
    scope_all: bool,
    min_level: Level,
    show_spans: bool,
    edges_all: bool,
    paused: Option<Snapshot>,
    /// Whether `paused` holds a snapshot. `render` takes it out while drawing.
    pause_state: bool,
    /// Selected log record by sequence number. `None` follows the newest.
    log_cursor: Option<u64>,
    trace: Option<Arc<str>>,
    trace_cursor: usize,
    small_pane: Pane,
    /// First visible row of each scrolled list, kept between frames for `scroll::offset`.
    /// Cells because drawing borrows the view immutably.
    log_offset: std::cell::Cell<usize>,
    trace_offset: std::cell::Cell<usize>,
    /// Per graph column.
    column_offsets: std::cell::RefCell<HashMap<usize, usize>>,
    /// Tap targets from the last frame, for `handle_mouse`.
    hits: std::cell::RefCell<Vec<(Rect, Hit)>>,
}

impl FlowView {
    /// The handle this view reads from, for a host app's own use of the store, such as
    /// [`Flow::latest_problem`] in its footer.
    pub fn flow(&self) -> &Flow {
        &self.flow
    }

    pub fn new(flow: Flow) -> Self {
        Self {
            flow,
            selected: 0,
            focus: Focus::Graph,
            scope_all: false,
            min_level: Level::TRACE,
            show_spans: false,
            edges_all: true,
            paused: None,
            pause_state: false,
            log_cursor: None,
            trace: None,
            trace_cursor: 0,
            log_offset: Default::default(),
            trace_offset: Default::default(),
            column_offsets: Default::default(),
            hits: Default::default(),
            small_pane: Pane::Graph,
        }
    }

    fn fresh(&self) -> Snapshot {
        let g = self.flow.lock();
        Snapshot {
            app: g.app.clone(),
            columns: g.columns.clone(),
            nodes: g.nodes.clone(),
            edges: g.edges.clone(),
            records: g.records.iter().cloned().collect(),
            now: g.now_sec(),
            dropped: g.dropped,
            taken: Instant::now(),
        }
    }

    fn with_snapshot<T>(&self, f: impl FnOnce(&Snapshot) -> T) -> T {
        match &self.paused {
            Some(s) => f(s),
            None => f(&self.fresh()),
        }
    }

    /// Handle a key. Returns false when the view doesn't use it (Esc with nothing to back out
    /// of, `q`, anything unbound), so the host app can close the view or act on it.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        let (dx, dy): (i32, i32) = match key.code {
            KeyCode::Left | KeyCode::Char('h') => (-1, 0),
            KeyCode::Right | KeyCode::Char('i') | KeyCode::Char('l') => (1, 0),
            KeyCode::Down | KeyCode::Char('n') | KeyCode::Char('j') => (0, 1),
            KeyCode::Up | KeyCode::Char('e') | KeyCode::Char('k') => (0, -1),
            KeyCode::PageDown => (0, 20),
            KeyCode::PageUp => (0, -20),
            _ => (0, 0),
        };
        if dx != 0 || dy != 0 {
            match (self.focus, self.trace.is_some()) {
                (Focus::Logs, true) if dy != 0 => {
                    self.trace_cursor = (self.trace_cursor as i64 + i64::from(dy)).max(0) as usize;
                }
                (Focus::Logs, false) if dy != 0 => self.move_log_cursor(dy),
                _ => self.move_node(dx, dy.signum()),
            }
            return true;
        }
        match key.code {
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Focus::Graph => Focus::Logs,
                    Focus::Logs => Focus::Graph,
                };
                self.small_pane = match self.small_pane {
                    Pane::Graph => Pane::Detail,
                    Pane::Detail => Pane::Logs,
                    Pane::Logs => Pane::Graph,
                };
                tracing::debug!(focus = ?self.focus, small_pane = ?self.small_pane, "focus moved");
            }
            KeyCode::Enter => self.enter(),
            KeyCode::Esc => {
                if self.trace.take().is_some() {
                    tracing::debug!("trace closed, back to logs");
                } else if self.focus == Focus::Logs {
                    self.focus = Focus::Graph;
                } else {
                    return false;
                }
            }
            KeyCode::Char('a') => {
                self.scope_all = !self.scope_all;
                self.log_cursor = None;
                tracing::debug!(scope_all = self.scope_all, "log scope toggled");
            }
            KeyCode::Char('f') => {
                self.min_level = match self.min_level {
                    Level::TRACE => Level::DEBUG,
                    Level::DEBUG => Level::INFO,
                    Level::INFO => Level::WARN,
                    Level::WARN => Level::ERROR,
                    _ => Level::TRACE,
                };
                self.log_cursor = None;
                tracing::debug!(min_level = %self.min_level, "log level filter changed");
            }
            KeyCode::Char('s') => {
                self.show_spans = !self.show_spans;
                self.log_cursor = None;
            }
            KeyCode::Char('x') => self.edges_all = !self.edges_all,
            KeyCode::Char('g') | KeyCode::Home => {
                self.log_cursor = self.with_snapshot(|s| self.filtered(s).first().map(|r| r.seq));
                self.trace_cursor = 0;
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.log_cursor = None;
                self.trace_cursor = usize::MAX;
            }
            KeyCode::Char(' ') => {
                self.paused = match self.paused.take() {
                    Some(_) => None,
                    None => Some(self.fresh()),
                };
                self.pause_state = self.paused.is_some();
                tracing::debug!(paused = self.pause_state, "pause toggled");
            }
            _ => return false,
        }
        true
    }

    /// Handle a mouse event: a tap, or the wheel. Returns false when a tap asks to leave the
    /// view (the footer's Back with nothing to back out of), so the host app can close it.
    pub fn handle_mouse(&mut self, m: MouseEvent) -> bool {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        match m.kind {
            MouseEventKind::ScrollDown => return self.handle_key(key(KeyCode::Down)),
            MouseEventKind::ScrollUp => return self.handle_key(key(KeyCode::Up)),
            MouseEventKind::Down(MouseButton::Left) => {}
            _ => return true,
        }
        let p = Position { x: m.column, y: m.row };
        let hit = self.hits.borrow().iter().find(|(r, _)| r.contains(p)).map(|(_, h)| *h);
        let Some(hit) = hit else {
            tracing::trace!(x = m.column, y = m.row, "tap on nothing tappable");
            return true;
        };
        tracing::debug!(?hit, "tap");
        match hit {
            Hit::Node(n) if n == self.selected && self.focus == Focus::Graph => self.enter(),
            Hit::Node(n) => {
                if n != self.selected {
                    self.selected = n;
                    self.log_cursor = None;
                }
                self.focus = Focus::Graph;
            }
            Hit::Log { current: true, .. } if self.focus == Focus::Logs => self.enter(),
            Hit::Log { seq, .. } => {
                self.focus = Focus::Logs;
                // The newest line is the followed one, as moving onto it with the keys does.
                let newest = self.with_snapshot(|s| self.filtered(s).last().map(|r| r.seq));
                self.log_cursor = if newest == Some(seq) { None } else { Some(seq) };
            }
            Hit::Trace { current: true, .. } if self.focus == Focus::Logs => self.enter(),
            Hit::Trace { index, .. } => {
                self.focus = Focus::Logs;
                self.trace_cursor = index;
            }
            Hit::Key(code) => return self.handle_key(key(code)),
        }
        true
    }

    fn move_node(&mut self, dx: i32, dy: i32) {
        let target = self.with_snapshot(|s| {
            let cols = columns_with_nodes(s);
            let Some(ci) = cols.iter().position(|(_, ns)| ns.contains(&self.selected)) else {
                return cols.first().and_then(|(_, ns)| ns.first().copied());
            };
            let row = cols[ci].1.iter().position(|&n| n == self.selected).unwrap_or(0);
            if dx != 0 {
                let nc = (ci as i32 + dx).clamp(0, cols.len() as i32 - 1) as usize;
                let ns = &cols[nc].1;
                ns.get(row.min(ns.len() - 1)).copied()
            } else {
                let ns = &cols[ci].1;
                let nr = (row as i32 + dy).clamp(0, ns.len() as i32 - 1) as usize;
                ns.get(nr).copied()
            }
        });
        if let Some(t) = target {
            if t != self.selected {
                self.selected = t;
                self.log_cursor = None;
            }
        }
    }

    fn move_log_cursor(&mut self, dy: i32) {
        let next = self.with_snapshot(|s| {
            let rows = self.filtered(s);
            if rows.is_empty() {
                return None;
            }
            let cur = match self.log_cursor {
                Some(seq) => rows.partition_point(|r| r.seq < seq).min(rows.len() - 1),
                None => rows.len() - 1,
            };
            let n = (cur as i64 + i64::from(dy)).clamp(0, rows.len() as i64 - 1) as usize;
            // Moving onto the newest line goes back to following.
            if n == rows.len() - 1 { None } else { Some(rows[n].seq) }
        });
        self.log_cursor = next;
    }

    fn enter(&mut self) {
        if let Some(t) = self.trace.clone() {
            // Enter on a trace entry selects that entry's node, so the graph and detail follow.
            let node = self.with_snapshot(|s| {
                let entries = trace_entries(s, &t);
                entries.get(self.trace_cursor.min(entries.len().saturating_sub(1))).map(|r| r.node)
            });
            if let Some(n) = node {
                self.selected = n;
            }
            return;
        }
        let pick = self.with_snapshot(|s| match self.focus {
            Focus::Logs => {
                let rows = self.filtered(s);
                let r = match self.log_cursor {
                    Some(seq) => rows.iter().find(|r| r.seq == seq),
                    None => rows.last(),
                };
                r.and_then(|r| r.trace.clone()).map(|t| (t, "selected log line"))
            }
            Focus::Graph => {
                let mine = || s.records.iter().rev().filter(|r| r.node == self.selected && r.trace.is_some());
                mine()
                    .find(|r| r.kind == Kind::Event && r.level <= Level::WARN)
                    .map(|r| (r.trace.clone().expect("filtered"), "latest warning or error on node"))
                    .or_else(|| mine().next().map(|r| (r.trace.clone().expect("filtered"), "latest record on node")))
            }
        });
        match pick {
            Some((t, why)) => {
                tracing::debug!(trace_id = %t, chose = why, "opening trace");
                self.trace = Some(t);
                self.trace_cursor = 0;
                self.focus = Focus::Logs;
                self.small_pane = Pane::Logs;
            }
            None => tracing::debug!(focus = ?self.focus, "no trace to open: the record has no trace ID"),
        }
    }

    fn filtered(&self, s: &Snapshot) -> Vec<Arc<Record>> {
        s.records
            .iter()
            .filter(|r| self.scope_all || r.node == self.selected)
            .filter(|r| r.level <= self.min_level)
            .filter(|r| self.show_spans || r.kind == Kind::Event)
            .cloned()
            .collect()
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        let snap = match self.paused.take() {
            Some(s) => s,
            None => self.fresh(),
        };
        if snap.nodes.get(self.selected).is_none() {
            self.selected = 0;
        }
        self.hits.borrow_mut().clear();
        let hints = footer_rows(&self.footer_items(), area.width);
        let [header, body, footer] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(hints.len() as u16)]).areas(area);
        fill(area, frame.buffer_mut());
        self.render_header(frame, header, &snap);

        if area.width < SMALL_W || area.height < SMALL_H {
            match self.small_pane {
                Pane::Graph => self.render_graph(frame.buffer_mut(), body, &snap),
                Pane::Detail => self.render_detail(frame, body, &snap),
                Pane::Logs => self.render_logs(frame, body, &snap),
            }
        } else {
            let [top, bottom] =
                Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(body);
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(bottom);
            self.render_graph(frame.buffer_mut(), top, &snap);
            self.render_detail(frame, left, &snap);
            self.render_logs(frame, right, &snap);
        }
        self.render_footer(frame, footer, &hints);
        // The paused snapshot was taken out above so the panes could borrow `self` mutably.
        if self.pause_state {
            self.paused = Some(snap);
        }
    }

    fn render_header(&self, frame: &mut Frame, area: Rect, s: &Snapshot) {
        let (mut ok, mut w, mut e) = (0, 0, 0);
        for n in &s.nodes {
            match n.health(s.now) {
                Health::Ok => ok += 1,
                Health::Warn => w += 1,
                Health::Error => e += 1,
                Health::Idle => {}
            }
        }
        let mut segs = vec![
            Line::from(s.app.clone()),
            Line::from(vec![
                chrome::Mark::Ok.span(),
                Span::raw(format!(" {ok} ")),
                chrome::Mark::Warn.span(),
                Span::raw(format!(" {w} ")),
                chrome::Mark::Err.span(),
                Span::raw(format!(" {e}")),
            ]),
            Line::from(format!("{} nodes  {} edges", s.nodes.len(), s.edges.len())),
        ];
        let mut records = vec![Span::raw(format!("{} records", s.records.len()))];
        if s.dropped > 0 {
            records.push(Span::styled(format!(" ({} rotated out)", s.dropped), Style::new().fg(p::muted())));
        }
        segs.push(Line::from(records));
        segs.push(Line::from(Local::now().format("%H:%M:%S").to_string()));
        if self.pause_state {
            segs.push(Line::from(Span::styled(
                format!("PAUSED {}s ago", s.taken.elapsed().as_secs()),
                Style::new().fg(p::warn()).add_modifier(Modifier::BOLD),
            )));
        }
        frame.render_widget(chrome::bar(chrome::header("flowmap", segs)), area);
    }

    /// The footer's hints, each with the key a tap on it presses (none for the first, which
    /// only says how to move).
    fn footer_items(&self) -> Vec<(String, Option<KeyCode>)> {
        let level = if self.min_level == Level::TRACE { "all".to_string() } else { format!("≥{}", self.min_level) };
        vec![
            ("hnei select".into(), None),
            (format!("Tab focus:{}", if self.focus == Focus::Graph { "graph" } else { "logs" }), Some(KeyCode::Tab)),
            ("Enter trace".into(), Some(KeyCode::Enter)),
            (format!("a logs:{}", if self.scope_all { "all" } else { "selected" }), Some(KeyCode::Char('a'))),
            (format!("f level:{level}"), Some(KeyCode::Char('f'))),
            (format!("s spans:{}", if self.show_spans { "on" } else { "off" }), Some(KeyCode::Char('s'))),
            (format!("x edges:{}", if self.edges_all { "all" } else { "selected" }), Some(KeyCode::Char('x'))),
            (format!("space {}", if self.pause_state { "resume" } else { "pause" }), Some(KeyCode::Char(' '))),
            ("Esc back".into(), Some(KeyCode::Esc)),
        ]
    }

    /// One row per line of hints, wrapped to the width, each tappable hint a target.
    fn render_footer(&self, frame: &mut Frame, area: Rect, rows: &[Vec<(String, Option<KeyCode>)>]) {
        for (y, row) in rows.iter().enumerate() {
            let line = Rect { y: area.y + y as u16, height: 1, ..area };
            let mut x = line.x + 1;
            for (text, code) in row {
                let w = text.chars().count() as u16;
                if let Some(code) = code {
                    self.hits.borrow_mut().push((Rect { x, y: line.y, width: w, height: 1 }, Hit::Key(*code)));
                }
                x += w + 2;
            }
            let text = row.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("  ");
            frame.render_widget(chrome::bar(chrome::hints(text)), line);
        }
    }

    fn render_graph(&self, buf: &mut Buffer, area: Rect, s: &Snapshot) {
        let cols = columns_with_nodes(s);
        if cols.is_empty() || area.width < 10 || area.height < 5 {
            Paragraph::new("no telemetry yet").style(Style::new().fg(p::muted())).render_into(area, buf);
            return;
        }
        let n = cols.len() as u16;
        let mut gap: u16 = 5;
        while gap > 1 && (area.width.saturating_sub(gap * (n - 1))) / n < 14 {
            gap -= 1;
        }
        let cw = (area.width.saturating_sub(gap * (n - 1)) / n).max(6);

        // Column frames and node boxes.
        let mut col_rects = Vec::with_capacity(cols.len());
        // Whether a column leaves an empty row between boxes, which skip edges can cross in.
        let mut spaced = Vec::with_capacity(cols.len());
        let mut boxes: HashMap<usize, (Rect, usize)> = HashMap::new();
        let mut hidden: Vec<(Rect, usize)> = Vec::new();
        for (ci, (c, ns)) in cols.iter().enumerate() {
            let r = Rect { x: area.x + ci as u16 * (cw + gap), y: area.y, width: cw, height: area.height };
            col_rects.push(r);
            let avail = r.height.saturating_sub(2);
            let k = ns.len() as u16;
            let spacing: u16 = if k * 4 <= avail + 1 { 1 } else { 0 };
            let fits = ((avail + spacing) / (3 + spacing)).max(1) as usize;
            spaced.push(spacing == 1);
            let sel_row = ns.iter().position(|&x| x == self.selected);
            let prev = self.column_offsets.borrow().get(&ci).copied().unwrap_or(0);
            let offset = match sel_row {
                Some(row) => crate::scroll::offset(prev, row, ns.len(), fits),
                None => prev.min(ns.len().saturating_sub(fits)),
            };
            self.column_offsets.borrow_mut().insert(ci, offset);
            for (row, &node) in ns.iter().enumerate().skip(offset).take(fits) {
                let y = r.y + 1 + (row - offset) as u16 * (3 + spacing);
                let b = Rect { x: r.x + 2, y, width: cw.saturating_sub(4).max(4), height: 3 };
                boxes.insert(node, (b, ci));
            }
            if ns.len() > fits {
                hidden.push((r, ns.len() - fits));
            }
            let worst = ns.iter().map(|&i| s.nodes[i].health(s.now)).max().unwrap_or(Health::Idle);
            let (mark, color) = health_mark(worst);
            Block::bordered()
                .border_style(Style::new().fg(chrome::border(false)))
                .title(Line::from(vec![
                    Span::styled(format!(" {mark} "), Style::new().fg(color)),
                    Span::styled(format!("{} ", s.columns[*c]), Style::new().fg(p::muted())),
                ]))
                .render_into(r, buf);
        }

        // Edges, dim ones first so highlighted ones draw on top.
        let mut order: Vec<(u8, usize)> = s
            .edges
            .iter()
            .enumerate()
            .filter(|(_, e)| boxes.contains_key(&e.from) && boxes.contains_key(&e.to))
            .filter_map(|(i, e)| {
                let touches = e.from == self.selected || e.to == self.selected;
                if !self.edges_all && !touches {
                    return None;
                }
                let active = e.series.sum(s.now, 60, LINES) > 0;
                Some((if touches { 2 } else if active { 1 } else { 0 }, i))
            })
            .collect();
        order.sort();
        // Lines first, arrowheads after, so a later edge's line can't paint over an earlier arrow.
        let mut arrows: Vec<(u16, u16, &'static str, Style)> = Vec::new();
        for (rank, i) in order {
            let e = &s.edges[i];
            let to_err = s.nodes[e.to].health(s.now) == Health::Error && e.series.sum(s.now, 60, LINES) > 0;
            let style = match (rank, to_err) {
                (_, true) => Style::new().fg(p::error()),
                (2, _) => Style::new().fg(p::highlight()).add_modifier(Modifier::BOLD),
                (1, _) => Style::new().fg(p::accent()),
                _ => Style::new().fg(p::muted()),
            };
            let (a, ca) = boxes[&e.from];
            let (b, cb) = boxes[&e.to];
            let (lo, hi) = (ca.min(cb), ca.max(cb));
            let corridor = hi > lo + 1 && spaced[lo + 1..hi].iter().all(|&s| s);
            arrows.push(draw_edge(buf, area, &col_rects, gap, i, (a, ca), (b, cb), corridor, style));
        }
        for (x, y, ch, style) in arrows {
            put(buf, area, x, y, ch, style);
        }

        // Boxes last, over the edges.
        for (&node, &(b, _)) in &boxes {
            self.draw_node(buf, b, &s.nodes[node], node == self.selected, s.now);
            self.hits.borrow_mut().push((b, Hit::Node(node)));
        }
        for (r, more) in hidden {
            let y = r.y + r.height.saturating_sub(2);
            buf.set_string(r.x + 2, y, format!("+{more} more"), Style::new().fg(p::muted()));
        }
    }

    fn draw_node(&self, buf: &mut Buffer, b: Rect, n: &Node, selected: bool, now: u64) {
        let health = n.health(now);
        let (mark, color) = health_mark(health);
        let border = if selected {
            Style::new().fg(p::fg_bright()).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(color)
        };
        let title_style = if selected {
            Style::new().fg(p::bg()).bg(color)
        } else {
            Style::new().fg(color)
        };
        fill(b, buf);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(if selected { BorderType::Thick } else { BorderType::Plain })
            .border_style(border)
            .title(Span::styled(format!("{mark} {}", n.label), title_style));
        let inner = block.inner(b);
        block.render_into(b, buf);

        let rate = n.series.sum(now, 10, LINES) as f64 / 10.0;
        let w = n.series.sum(now, HISTORY_SECS, WARNS);
        let e = n.series.sum(now, HISTORY_SECS, ERRORS);
        let mut spans = vec![Span::styled(format!("{rate:.1}/s"), Style::new().fg(p::accent()))];
        if w > 0 {
            spans.push(Span::styled(format!(" ▲{w}"), Style::new().fg(p::warn())));
        }
        if e > 0 {
            spans.push(Span::styled(format!(" ✖{e}"), Style::new().fg(p::error())));
        }
        Line::from(spans).render_into(inner, buf);
    }

    fn render_detail(&self, frame: &mut Frame, area: Rect, s: &Snapshot) {
        let Some(n) = s.nodes.get(self.selected) else { return };
        let health = n.health(s.now);
        let (mark, color) = health_mark(health);
        let word = match health {
            Health::Idle => "Idle",
            Health::Ok => "Healthy",
            Health::Warn => "Warning",
            Health::Error => "Error",
        };
        let block = Block::bordered()
            .border_style(Style::new().fg(chrome::border(self.focus == Focus::Graph)))
            .title(Line::from(vec![
                Span::styled(format!(" {mark} {word} "), Style::new().fg(color)),
                Span::styled(format!("{} ", n.label), Style::new().add_modifier(Modifier::BOLD)),
                Span::styled(format!("· {} ", s.columns.get(n.column).cloned().unwrap_or_default()), Style::new().fg(p::muted())),
            ]));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [text_area, spark_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(6)]).areas(inner);

        let rate = n.series.sum(s.now, 10, LINES) as f64 / 10.0;
        let w = n.series.sum(s.now, HISTORY_SECS, WARNS);
        let e = n.series.sum(s.now, HISTORY_SECS, ERRORS);
        let mut lines = vec![
            Line::from(vec![
                Span::raw(format!("lines {rate:.1}/s  ")),
                Span::styled(format!("warn {w}  "), Style::new().fg(if w > 0 { p::warn() } else { p::muted() })),
                Span::styled(format!("err {e}"), Style::new().fg(if e > 0 { p::error() } else { p::muted() })),
                Span::styled(format!(" (5m)  total {}", n.total), Style::new().fg(p::muted())),
            ]),
            Line::styled(
                match n.last_seen {
                    Some(t) => format!("last seen {} ago", ago(t)),
                    None => "never seen".into(),
                },
                Style::new().fg(p::muted()),
            ),
        ];
        if !n.prefixes.is_empty() {
            lines.push(Line::styled(format!("targets {}", n.prefixes.join(", ")), Style::new().fg(p::muted())));
        }
        for ed in s.edges.iter().filter(|ed| ed.to == self.selected) {
            lines.push(edge_line("in  ◂ ", &s.nodes[ed.from].label, ed, s.now));
        }
        for ed in s.edges.iter().filter(|ed| ed.from == self.selected) {
            lines.push(edge_line("out ▸ ", &s.nodes[ed.to].label, ed, s.now));
        }
        let room = (text_area.height as usize).saturating_sub(lines.len());
        let issues: Vec<_> = s
            .records
            .iter()
            .rev()
            .filter(|r| r.node == self.selected && r.kind == Kind::Event && r.level <= Level::WARN)
            .take(room)
            .collect();
        for r in issues {
            let c = if r.level == Level::ERROR { p::error() } else { p::warn() };
            lines.push(Line::from(vec![
                Span::styled("⚑ ", Style::new().fg(c)),
                Span::styled(format!("{:>4} ", ago(r.mono)), Style::new().fg(p::muted())),
                Span::styled(format!("{} ", r.message), Style::new().fg(c)),
                Span::styled(r.fields.clone(), Style::new().fg(p::muted())),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), text_area);

        // Sparkline draws from the left and clips on the right, so keep only the newest points that fit.
        let fit = usize::from(spark_area.width).min(60);
        let l = n.series.last(s.now, fit, LINES);
        let er = n.series.last(s.now, fit, ERRORS);
        let [l1, l2, l3, l4] = Layout::vertical([Constraint::Length(1), Constraint::Length(2), Constraint::Length(1), Constraint::Length(2)]).areas(spark_area);
        frame.render_widget(Line::styled(format!("lines/s 60s  peak {}", l.iter().max().unwrap_or(&0)), Style::new().fg(p::muted())), l1);
        frame.render_widget(Sparkline::default().data(&l).style(Style::new().fg(p::accent())), l2);
        frame.render_widget(Line::styled(format!("errors/s 60s  peak {}", er.iter().max().unwrap_or(&0)), Style::new().fg(p::muted())), l3);
        frame.render_widget(Sparkline::default().data(&er).style(Style::new().fg(p::error())), l4);
    }

    fn render_logs(&mut self, frame: &mut Frame, area: Rect, s: &Snapshot) {
        let focused = self.focus == Focus::Logs;
        let border = Style::new().fg(chrome::border(focused));
        if let Some(t) = self.trace.clone() {
            let entries = trace_entries(s, &t);
            self.trace_cursor = self.trace_cursor.min(entries.len().saturating_sub(1));
            let span_ms = match (entries.first(), entries.last()) {
                (Some(a), Some(b)) => b.mono.duration_since(a.mono).as_millis(),
                _ => 0,
            };
            let block = Block::bordered()
                .border_style(border)
                .title(format!(" Trace {t} · {} entries · {span_ms} ms ", entries.len()));
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let start = entries.first().map(|r| r.mono);
            let first = crate::scroll::offset(self.trace_offset.get(), self.trace_cursor, entries.len(), inner.height as usize);
            self.trace_offset.set(first);
            let rows: Vec<Line> = window(entries.len(), first, inner.height as usize)
                .enumerate()
                .map(|(y, i)| {
                    let r = &entries[i];
                    let row = Rect { y: inner.y + y as u16, height: 1, ..inner };
                    self.hits.borrow_mut().push((row, Hit::Trace { index: i, current: i == self.trace_cursor }));
                    let rel = start.map(|st| r.mono.duration_since(st).as_millis()).unwrap_or(0);
                    let mut spans = vec![
                        Span::styled(r.at.format("%H:%M:%S%.3f ").to_string(), Style::new().fg(p::muted())),
                        Span::styled(format!("+{rel:>5}ms "), Style::new().fg(p::muted())),
                        Span::raw("  ".repeat(r.depth as usize)),
                    ];
                    spans.extend(record_spans(r, &s.nodes[r.node].label));
                    spans.push(Span::styled(format!("  {}", r.target), Style::new().fg(p::muted())));
                    let mut line = Line::from(spans);
                    if i == self.trace_cursor && focused {
                        line = line.style(chrome::selected(true));
                    }
                    line
                })
                .collect();
            frame.render_widget(Paragraph::new(rows), inner);
            return;
        }

        let rows = self.filtered(s);
        let scope = if self.scope_all { "all".to_string() } else { s.nodes.get(self.selected).map(|n| n.label.clone()).unwrap_or_default() };
        let level = if self.min_level == Level::TRACE { String::new() } else { format!(" [≥{}]", self.min_level) };
        let spans = if self.show_spans { "" } else { " [spans hidden]" };
        let follow = if self.log_cursor.is_none() { " following" } else { "" };
        let block = Block::bordered()
            .border_style(border)
            .title(format!(" Logs: {scope}{level}{spans} · {} lines{follow} ", rows.len()));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if rows.is_empty() {
            return;
        }
        let cur = match self.log_cursor {
            Some(seq) => rows.partition_point(|r| r.seq < seq).min(rows.len() - 1),
            None => rows.len() - 1,
        };
        let first = crate::scroll::offset(self.log_offset.get(), cur, rows.len(), inner.height as usize);
        self.log_offset.set(first);
        let lines: Vec<Line> = window(rows.len(), first, inner.height as usize)
            .enumerate()
            .map(|(y, i)| {
                let r = &rows[i];
                let row = Rect { y: inner.y + y as u16, height: 1, ..inner };
                self.hits.borrow_mut().push((row, Hit::Log { seq: r.seq, current: i == cur }));
                let mut spans = vec![Span::styled(r.at.format("%H:%M:%S ").to_string(), Style::new().fg(p::muted()))];
                spans.extend(record_spans(r, &s.nodes[r.node].label));
                let mut line = Line::from(spans);
                if i == cur && focused {
                    line = line.style(chrome::selected(true));
                }
                line
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// Footer hints laid out in as few rows as fit `width`, two spaces apart after a one-column
/// margin, as `chrome::hints` draws them.
fn footer_rows(items: &[(String, Option<KeyCode>)], width: u16) -> Vec<Vec<(String, Option<KeyCode>)>> {
    let mut rows: Vec<Vec<(String, Option<KeyCode>)>> = vec![];
    let mut used = 0u16;
    for (text, code) in items {
        let w = text.chars().count() as u16 + 2;
        if rows.is_empty() || used + w > width.saturating_sub(1) {
            rows.push(vec![]);
            used = 0;
        }
        rows.last_mut().expect("pushed").push((text.clone(), *code));
        used += w;
    }
    rows
}

/// Columns in declared order, each with its node indices, skipping empty columns.
fn columns_with_nodes(s: &Snapshot) -> Vec<(usize, Vec<usize>)> {
    (0..s.columns.len())
        .map(|c| (c, s.nodes.iter().enumerate().filter(|(_, n)| n.column == c).map(|(i, _)| i).collect::<Vec<_>>()))
        .filter(|(_, ns)| !ns.is_empty())
        .collect()
}

fn trace_entries(s: &Snapshot, t: &Arc<str>) -> Vec<Arc<Record>> {
    s.records.iter().filter(|r| r.trace.as_deref() == Some(&**t)).cloned().collect()
}

/// Indices of a `height`-row window over `len` rows starting at `first` (from `scroll::offset`).
fn window(len: usize, first: usize, height: usize) -> std::ops::Range<usize> {
    let start = first.min(len.saturating_sub(height));
    start..(start + height).min(len)
}

fn health_mark(h: Health) -> (&'static str, Color) {
    match h {
        Health::Idle => (chrome::Mark::Unknown.glyph(), chrome::Mark::Unknown.color()),
        Health::Ok => (chrome::Mark::Ok.glyph(), chrome::Mark::Ok.color()),
        Health::Warn => (chrome::Mark::Warn.glyph(), chrome::Mark::Warn.color()),
        Health::Error => (chrome::Mark::Err.glyph(), chrome::Mark::Err.color()),
    }
}

fn level_style(l: Level) -> Style {
    match l {
        Level::ERROR => Style::new().fg(p::error()),
        Level::WARN => Style::new().fg(p::warn()),
        Level::INFO => Style::new().fg(p::info()),
        Level::DEBUG => Style::new().fg(p::accent()),
        _ => Style::new().fg(p::muted()),
    }
}

fn record_spans(r: &Record, node: &str) -> Vec<Span<'static>> {
    let mut v = vec![Span::styled(format!("{:<5} ", r.level), level_style(r.level)), Span::styled(format!("{node} "), Style::new().fg(p::muted()))];
    match r.kind {
        Kind::Event => {
            let style = if r.level <= Level::WARN { level_style(r.level) } else { Style::new() };
            v.push(Span::styled(format!("{} ", r.message), style));
        }
        Kind::SpanOpen => v.push(Span::styled(format!("▶ {} ", r.name), Style::new().fg(p::accent()))),
        Kind::SpanClose { busy } => {
            v.push(Span::styled(format!("◀ {} {:.1}ms ", r.name, busy.as_secs_f64() * 1000.0), Style::new().fg(p::accent())))
        }
    }
    if !r.fields.is_empty() {
        v.push(Span::styled(r.fields.clone(), Style::new().fg(p::muted())));
    }
    v
}

fn edge_line(prefix: &str, other: &str, e: &Edge, now: u64) -> Line<'static> {
    let rate = e.series.sum(now, 60, LINES) as f64 / 60.0;
    Line::from(vec![
        Span::styled(prefix.to_string(), Style::new().fg(p::muted())),
        Span::styled(format!("{other} "), Style::new().fg(p::accent())),
        Span::raw(format!("{rate:.2}/s")),
        Span::styled(format!("  total {}", e.total), Style::new().fg(p::muted())),
    ])
}

fn ago(t: Instant) -> String {
    let s = t.elapsed().as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        _ => format!("{}h", s / 3600),
    }
}

fn put(buf: &mut Buffer, clip: Rect, x: u16, y: u16, ch: &str, style: Style) {
    if x >= clip.x && x < clip.right() && y >= clip.y && y < clip.bottom() {
        buf[(x, y)].set_symbol(ch).set_style(style);
    }
}

/// Route one edge: out of the source box's side, along a lane in the gap next to its column,
/// then across to the destination box's side. An edge that skips columns crosses them in the
/// empty row under the destination box (`corridor`), so it doesn't run through their boxes.
/// Returns the arrowhead for the caller to draw last.
#[allow(clippy::too_many_arguments)]
fn draw_edge(
    buf: &mut Buffer,
    clip: Rect,
    cols: &[Rect],
    gap: u16,
    idx: usize,
    (a, ca): (Rect, usize),
    (b, cb): (Rect, usize),
    corridor: bool,
    style: Style,
) -> (u16, u16, &'static str, Style) {
    let ay = a.y + 1;
    let by = b.y + 1;
    let hline = |buf: &mut Buffer, x0: u16, x1: u16, y: u16| {
        for x in x0.min(x1)..=x0.max(x1) {
            put(buf, clip, x, y, "·", style);
        }
    };
    let vline = |buf: &mut Buffer, x: u16, y0: u16, y1: u16| {
        for y in y0.min(y1)..=y0.max(y1) {
            put(buf, clip, x, y, "┊", style);
        }
        put(buf, clip, x, y0, "·", style);
        put(buf, clip, x, y1, "·", style);
    };
    let lane = (idx as u16) % gap.max(1);
    // The empty row below the destination box, or above it at the bottom of the area.
    let cy = if b.bottom() < clip.bottom().saturating_sub(1) { b.bottom() } else { b.y.saturating_sub(1) };
    if ca < cb {
        let x = cols[ca].right() + lane;
        hline(buf, a.right(), x, ay);
        if corridor {
            let x2 = cols[cb - 1].right() + lane;
            vline(buf, x, ay, cy);
            hline(buf, x, x2, cy);
            vline(buf, x2, cy, by);
            hline(buf, x2, b.x.saturating_sub(1), by);
        } else {
            vline(buf, x, ay, by);
            hline(buf, x, b.x.saturating_sub(1), by);
        }
        (b.x.saturating_sub(1), by, "▸", style)
    } else if ca > cb {
        let x = cols[ca].x.saturating_sub(1 + lane);
        hline(buf, a.x.saturating_sub(1), x, ay);
        if corridor {
            let x2 = cols[cb + 1].x.saturating_sub(1 + lane);
            vline(buf, x, ay, cy);
            hline(buf, x, x2, cy);
            vline(buf, x2, cy, by);
            hline(buf, x2, b.right(), by);
        } else {
            vline(buf, x, ay, by);
            hline(buf, x, b.right(), by);
        }
        (b.right(), by, "◂", style)
    } else {
        let x = a.right();
        vline(buf, x, ay, by);
        (x, by, "◂", style)
    }
}

/// `Widget::render` by value, for widgets used once.
trait RenderInto {
    fn render_into(self, area: Rect, buf: &mut Buffer);
}

/// Clear `area` to Carnation's background and foreground rather than the terminal's defaults, so
/// the view looks the same whatever the host app or terminal draws underneath.
fn fill(area: Rect, buf: &mut Buffer) {
    Clear.render_into(area, buf);
    Block::new().style(Style::new().bg(p::bg()).fg(p::fg())).render_into(area, buf);
}

impl<W: ratatui::widgets::Widget> RenderInto for W {
    fn render_into(self, area: Rect, buf: &mut Buffer) {
        self.render(area, buf);
    }
}
