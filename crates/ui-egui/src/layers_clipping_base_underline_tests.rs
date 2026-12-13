//! A clipping stack marks the clipped layers and uses plain names for the entire stack.
use craft::layers::ui::tree::{LayerInfo, LayerTree};
use craft::ui::list::LabelUnderline;
use photocraft_doc::LayerId;
use serde_json::json;

use super::PhotoLayers;
use crate::PhotocraftApp;

/// Adds a layer above the active one and returns its id.
fn new_layer(app: &mut PhotocraftApp) -> LayerId {
    app.run("layer.new.layer", json!({})).unwrap();
    app.session.active().and_then(|st| st.active_layer()).expect("the new layer is active")
}

fn info(app: &PhotocraftApp, id: LayerId) -> LayerInfo {
    let st = app.session.active().expect("a document");
    PhotoLayers::new(app, st, &Default::default(), false, None).info(&id)
}

#[test]
fn a_clipping_stack_marks_its_clipped_layers_and_keeps_plain_names() {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 32, "height": 24})).unwrap();
    let background = app.session.active().and_then(|st| st.active_layer()).expect("the Background");
    let base = new_layer(&mut app);
    let clipped = new_layer(&mut app);
    let top = new_layer(&mut app);

    app.run("layer.createClippingMask", json!({"layer": clipped.0})).unwrap();
    app.run("layer.createClippingMask", json!({"layer": top.0})).unwrap();
    for (id, marked) in [(background, false), (base, false), (clipped, true), (top, true)] {
        let row = info(&app, id);
        assert_eq!(row.clipped, marked);
        assert_eq!(row.underline, LabelUnderline::None);
    }

    app.run("layer.releaseClippingMask", json!({"layer": top.0})).unwrap();
    assert!(!info(&app, top).clipped);
    assert!(info(&app, clipped).clipped);

    app.run("layer.releaseClippingMask", json!({"layer": clipped.0})).unwrap();
    assert!(!info(&app, clipped).clipped);
}
