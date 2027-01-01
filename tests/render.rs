use ratatui::{Terminal, backend::TestBackend, crossterm::event::{KeyCode, KeyEvent}};
use tracing_subscriber::prelude::*;

mod demo {
    pub mod app {
        pub fn key() {
            let span = tracing::info_span!("action", trace_id = "abc123", action = "refresh");
            let _g = span.enter();
            tracing::info!("refresh requested");
            super::api::fetch();
        }
    }
    pub mod api {
        pub fn fetch() {
            let span = tracing::info_span!("http", peer = "sonarr", path = "/api/v3/queue");
            let _g = span.enter();
            tracing::warn!(status = 503, "upstream unavailable, retrying");
            tracing::error!(attempts = 3, "giving up");
        }
    }
}

fn screen(term: &Terminal<TestBackend>) -> String {
    let buf = term.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn renders_graph_and_trace() {
    let topo = flowmap::Topology::new("demo")
        .column("Input").node("ui", "UI loop", &["render::demo::app"])
        .column("Work").node("api", "API client", &["render::demo::api"])
        .column("Services").node("sonarr", "Sonarr", &[]);
    let (layer, flow) = flowmap::layer(&topo);
    let sub = tracing_subscriber::registry().with(layer);
    tracing::subscriber::with_default(sub, || demo::app::key());

    assert_eq!(flow.health_counts(), (2, 0, 1)); // ui, sonarr ok; api errored
    let mut view = flowmap::FlowView::new(flow);
    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
    term.draw(|f| view.render(f, f.area())).unwrap();
    let s = screen(&term);
    println!("{s}");
    for want in ["UI loop", "API client", "Sonarr", "Logs: UI loop", "refresh requested"] {
        assert!(s.contains(want), "missing {want}");
    }

    // Move to the API node and open its latest error's trace.
    assert!(view.handle_key(KeyEvent::from(KeyCode::Char('i'))));
    assert!(view.handle_key(KeyEvent::from(KeyCode::Enter)));
    term.draw(|f| view.render(f, f.area())).unwrap();
    let s = screen(&term);
    println!("{s}");
    assert!(s.contains("Trace abc123"), "trace pane missing");
    assert!(s.contains("giving up"));
    assert!(s.contains("refresh requested"), "trace should include the parent's event");
    assert!(view.handle_key(KeyEvent::from(KeyCode::Esc)), "Esc closes the trace");
    assert!(view.handle_key(KeyEvent::from(KeyCode::Esc)), "Esc returns focus to the graph");
    assert!(!view.handle_key(KeyEvent::from(KeyCode::Esc)), "Esc on the graph is left to the host");
}

#[test]
fn skip_edges_cross_in_the_gap_row() {
    let topo = flowmap::Topology::new("skip")
        .column("A").node("a", "Alpha", &["render::skip::a"])
        .column("B").node("b", "Bravo", &["render::skip::b"])
        .column("C").node("c", "Charlie", &[]);
    let (layer, flow) = flowmap::layer(&topo);
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || skip::a::go());
    let mut view = flowmap::FlowView::new(flow);
    let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
    term.draw(|f| view.render(f, f.area())).unwrap();
    let s = screen(&term);
    println!("{s}");
    // Bravo's box row (y=3) must not have an edge glyph entering its left side.
    let row: Vec<&str> = s.lines().collect();
    let bravo = row[3];
    let i = bravo.find("│0.0/s").or_else(|| bravo.find("│")).unwrap();
    assert!(!bravo[..i].ends_with('▸'), "skip edge points into Bravo: {bravo}");
}

mod skip {
    pub mod a {
        pub fn go() {
            let _s = tracing::info_span!("call", peer = "c").entered();
            tracing::info!("direct to C");
        }
    }
}

#[test]
fn draws_on_carnation_not_the_terminal_background() {
    let topo = flowmap::Topology::new("demo").column("Input").node("ui", "UI loop", &["render::demo::app"]);
    let (layer, flow) = flowmap::layer(&topo);
    let sub = tracing_subscriber::registry().with(layer);
    tracing::subscriber::with_default(sub, || demo::app::key());
    let mut view = flowmap::FlowView::new(flow);
    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
    term.draw(|f| view.render(f, f.area())).unwrap();
    let buf = term.backend().buffer();
    let reset = buf
        .content
        .iter()
        .filter(|c| c.bg == ratatui::style::Color::Reset || c.fg == ratatui::style::Color::Reset)
        .count();
    assert_eq!(reset, 0, "every cell should carry an explicit colour");
    assert_eq!(buf[(70, 20)].bg, palette::tui::bg());
}

#[test]
fn spyglass_chrome_and_latest_problem() {
    let topo = flowmap::Topology::new("demo")
        .column("Input").node("ui", "UI loop", &["render::demo::app"])
        .column("Work").node("api", "API client", &["render::demo::api"]);
    let (layer, flow) = flowmap::layer(&topo);
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), demo::app::key);

    let p = flow.latest_problem(std::time::Duration::from_secs(30)).expect("an error was logged");
    assert_eq!(p.level, tracing::Level::ERROR);
    assert_eq!(p.text, "giving up attempts=3");

    let mut view = flowmap::FlowView::new(flow);
    let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
    term.draw(|f| view.render(f, f.area())).unwrap();
    let buf = term.backend().buffer();
    assert_eq!(buf[(0, 0)].bg, palette::tui::surface(), "header bar");
    assert_eq!(buf[(0, 39)].bg, palette::tui::surface(), "footer bar");
    let s = screen(&term);
    assert!(s.lines().next().unwrap().starts_with(" flowmap │ demo │"), "{s}");
    assert!(!s.contains('╭'), "no rounded corners");
}

/// Where `text` first appears on screen, as (column, row).
fn find(term: &Terminal<TestBackend>, text: &str) -> (u16, u16) {
    let s = screen(term);
    for (y, line) in s.lines().enumerate() {
        if let Some(i) = line.find(text) {
            // Byte offset to column: box-drawing characters are several bytes wide.
            return (line[..i].chars().count() as u16, y as u16);
        }
    }
    panic!("{text} not on screen:\n{s}");
}

fn tap(view: &mut flowmap::FlowView, (x, y): (u16, u16)) -> bool {
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    view.handle_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE })
}

/// The same path as `renders_graph_and_trace`, by taps on a phone-sized screen: a node, a second
/// tap for its trace, the footer's hints as buttons, and Back to leave.
#[test]
fn taps_select_open_and_go_back() {
    let topo = flowmap::Topology::new("demo")
        .column("Input").node("ui", "UI loop", &["render::demo::app"])
        .column("Work").node("api", "API client", &["render::demo::api"]);
    let (layer, flow) = flowmap::layer(&topo);
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || demo::app::key());
    let mut view = flowmap::FlowView::new(flow);
    let mut term = Terminal::new(TestBackend::new(50, 40)).unwrap();
    let draw = |term: &mut Terminal<TestBackend>, view: &mut flowmap::FlowView| {
        term.draw(|f| view.render(f, f.area())).unwrap();
    };
    draw(&mut term, &mut view);
    let s = screen(&term);
    println!("{s}");
    assert!(s.contains("Esc back"), "the footer wraps, so every hint is on screen at 50 columns");

    // First tap selects the API node, the second opens its latest error's trace.
    let api = find(&term, "API cl");
    assert!(tap(&mut view, api));
    draw(&mut term, &mut view);
    assert!(tap(&mut view, find(&term, "API cl")));
    // The trace shows in the logs pane, one Tab-press away on a small screen: it switches there.
    draw(&mut term, &mut view);
    let s = screen(&term);
    println!("{s}");
    assert!(s.contains("Trace abc123"), "trace pane missing");

    // The footer's `f level` is a button: one tap narrows the logs to debug and above.
    assert!(tap(&mut view, find(&term, "f level:all")));
    draw(&mut term, &mut view);
    assert!(screen(&term).contains("f level:≥DEBUG"));

    // Back closes the trace, then leaves focus on the graph, then asks the host to close.
    assert!(tap(&mut view, find(&term, "Esc back")));
    draw(&mut term, &mut view);
    assert!(tap(&mut view, find(&term, "Esc back")));
    draw(&mut term, &mut view);
    assert!(!tap(&mut view, find(&term, "Esc back")), "Back with nothing to back out of is left to the host");
}
