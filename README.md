# flowmap

A topology and trace view of an app's own `tracing` telemetry, rendered inside the app with ratatui.

A `tracing` Layer feeds a bounded in-memory ring (20k records by default). Nodes are the app's components, declared as columns of `tracing` target prefixes. Edges come from span parents and from `peer = "<system>"` fields on spans. Selecting a node shows its rates, edges, recent warnings and errors, and its logs. Enter on a record opens its trace: every span and event sharing its `trace_id`, in order.

```rust
let topo = flowmap::Topology::new("myapp")
    .column("Input").node("ui", "UI loop", &["myapp::app", "myapp::ui"])
    .column("Work").node("api", "API client", &["myapp::api"]);
let (layer, flow) = flowmap::layer(&topo);
tracing_subscriber::registry().with(file_layer).with(layer.with_filter(filter)).init();

let mut view = flowmap::FlowView::new(flow);
// draw: view.render(frame, area)   keys: if !view.handle_key(key) { /* host handles it */ }
```

Keys while the view has focus: arrows or h/n/e/i (and j/k/l) move, Tab switches graph/logs focus, Enter opens a trace, Esc backs out, `a` logs scope, `f` level filter, `s` spans, `x` edges, space pause, g/G top/bottom. Ctrl+anything passes through.

`flowmap::palette` holds Carnation, the shared dark palette. The canonical copy is `themes/carnation.nix` in KaheroH/nixos.

Used by arrtui, dulive and forgelink.
