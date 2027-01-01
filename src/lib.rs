//! flowmap: a topology and trace view of an app's own `tracing` telemetry, inside the app.
//!
//! ```ignore
//! let topo = flowmap::Topology::new("myapp")
//!     .column("Input").node("ui", "UI loop", &["myapp::app", "myapp::ui"])
//!     .column("Work").node("api", "API client", &["myapp::api"]);
//! let (layer, flow) = flowmap::layer(&topo);
//! tracing_subscriber::registry().with(file_layer).with(layer.with_filter(filter)).init();
//! let mut view = flowmap::FlowView::new(flow);
//! // in the draw loop: view.render(frame, area); in the key handler: view.handle_key(key);
//! // for taps (Termux sends touches as mouse events): view.handle_mouse(mouse)
//! ```
//!
//! Keys the view uses while it has focus, so a host app shouldn't toggle the view with any of
//! them: arrows, h/n/e/i (and j/k/l), PageUp/PageDown, Home/End, g/G, Tab, Enter, Esc, a, f, s, x,
//! space. `handle_key` returns false for anything else, and for Esc once there's nothing left to
//! back out of. Ctrl+anything is always passed through.

mod layer;
pub mod palette;
pub mod scroll;
mod store;
mod topology;
mod view;

pub use layer::FlowLayer;
pub use store::{Flow, Health, Problem};
pub use topology::Topology;
pub use view::FlowView;

/// Records kept in memory by default (events plus span open/close).
pub const DEFAULT_CAPACITY: usize = 20_000;

/// The layer to add to the subscriber, and the handle the view reads from.
pub fn layer(topology: &Topology) -> (FlowLayer, Flow) {
    layer_with_capacity(topology, DEFAULT_CAPACITY)
}

pub fn layer_with_capacity(topology: &Topology, capacity: usize) -> (FlowLayer, Flow) {
    let flow = Flow::new(topology, capacity.max(1));
    (FlowLayer::new(flow.clone()), flow)
}
