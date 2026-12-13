use std::cell::RefCell;
use std::rc::Rc;

use egui::{Context, Pos2, RawInput, Rect, ViewportCommand, ViewportEvent, ViewportId, ViewportInfo, vec2};
use serde_json::json;

use crate::PhotocraftApp;

#[test]
fn hosted_dialogs_keep_their_native_windows_usable() {
    let main = Rect::from_min_size(egui::pos2(40.0, 50.0), vec2(1100.0, 800.0));
    let moved = Rect::from_min_size(egui::pos2(main.right() + 24.0, 80.0), vec2(760.0, 590.0));
    // Substitute for the OS integration, including the window's geometry after creation.
    let windows = Rc::new(RefCell::new((false, Vec::new(), Vec::new())));
    let render = Rc::clone(&windows);
    Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let close = {
            let mut render = render.borrow_mut();
            render.1.push((viewport.ids.this, viewport.ids.parent, viewport.builder.position, viewport.builder.decorations, viewport.builder.inner_size));
            render.0
        };
        let mut viewports = ctx.input(|input| input.raw.viewports.clone());
        let window = viewports
            .get(&viewport.ids.this)
            .and_then(|info| info.inner_rect)
            .unwrap_or_else(|| Rect::from_min_size(main.min, viewport.builder.inner_size.unwrap_or(moved.size())));
        let child = ViewportInfo {
            inner_rect: Some(window),
            focused: Some(true),
            native_pixels_per_point: Some(1.0),
            events: if close { vec![ViewportEvent::Close] } else { Vec::new() },
            ..Default::default()
        };
        viewports.insert(viewport.ids.this, child);
        let input =
            RawInput { viewport_id: viewport.ids.this, viewports, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window.size())), ..Default::default() };
        let output = crate::testing::run_ui(ctx, input, |ui| (viewport.viewport_ui_cb)(ui));
        if let Some(child) = output.viewport_output.get(&viewport.ids.this) {
            render.borrow_mut().2.extend(child.commands.iter().cloned());
        }
    });

    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    let ctx = app.ctx().clone();
    ctx.set_embed_viewports(false);
    let root_input = |child: Option<(ViewportId, Rect)>| {
        let mut input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, main.size())), ..Default::default() };
        let root = input.viewports.entry(ViewportId::ROOT).or_default();
        root.inner_rect = Some(main);
        root.outer_rect = Some(main);
        root.monitor_size = Some(vec2(2560.0, 1440.0));
        root.native_pixels_per_point = Some(1.0);
        if let Some((id, rect)) = child {
            input.viewports.insert(id, ViewportInfo { inner_rect: Some(rect), outer_rect: Some(rect), ..Default::default() });
        }
        input
    };

    let open_dialogs: [fn(&mut PhotocraftApp); 6] = [
        |app| {
            crate::prefs_ui::open_preferences(app, "general");
        },
        |app| {
            super::credits::open_system_info(app);
        },
        |app| {
            app.run("file.new", json!({"width": 8, "height": 8})).expect("open a document");
            app.run("layer.new.layer", json!({})).expect("make an unsaved change");
            let ctx = app.ctx().clone();
            crate::menus::invoke(app, &ctx, "file.close", json!({})).expect("request Close");
            crate::discard_ui::take(app, &ctx);
            assert!(app.discard.is_some(), "the close is waiting for an answer");
        },
        |app| {
            crate::layer_style::open(app, Some("blendingOptions")).expect("open the layer style");
        },
        |app| {
            crate::color_picker_ui::open(app, "background");
        },
        |app| {
            crate::pattern_fill_ui::open_new(app).expect("open Pattern Fill");
        },
    ];
    for (index, open) in open_dialogs.into_iter().enumerate() {
        let take_fit = |dialog, output: egui::FullOutput| {
            let commands = std::mem::take(&mut windows.borrow_mut().2);
            let outer = output.viewport_output.get(&dialog).into_iter().flat_map(|child| &child.commands);
            commands.iter().chain(outer).find_map(|cmd| match cmd {
                ViewportCommand::InnerSize(size) => Some(*size),
                _ => None,
            })
        };
        open(&mut app);
        let output = crate::testing::run_ui(&ctx, root_input(None), |ui| super::run(&mut app, ui));
        let opened = std::mem::take(&mut windows.borrow_mut().1);
        let dialog = opened.first().expect("the dialog opens an OS window").0;
        assert!(opened.iter().all(|(id, parent, _, decorated, _)| *id == dialog && *parent == ViewportId::ROOT && *decorated == Some(false)));
        let size = opened.iter().find_map(|event| event.4).expect("a native modal has an initial size");
        assert!(size.y > 100.0, "the initial height leaves room for the body and buttons");
        if index == 3 {
            assert!(size.x > 600.0, "Layer Style leaves room for the effect list, settings and buttons");
            assert!(size.y < 600.0, "Blending Options opens without the unused space below its controls");
        }
        if index == 4 {
            assert!(size.x >= 600.0, "the Color Picker leaves room for both groups of number fields");
        }
        let mut fitted = take_fit(dialog, output);
        let mut placed = Rect::from_min_size(moved.min, fitted.unwrap_or(size));

        for pass in 0..4 {
            let output = crate::testing::run_ui(&ctx, root_input(Some((dialog, placed))), |ui| super::run(&mut app, ui));
            if let Some(fit) = take_fit(dialog, output) {
                assert!(pass == 0 && fitted.is_none(), "the initial fit runs once, after the window reports its geometry");
                fitted = Some(fit);
                placed = Rect::from_min_size(placed.min, fit);
            }
            let shown = std::mem::take(&mut windows.borrow_mut().1);
            assert!(shown.iter().any(|(id, _, position, _, _)| *id == dialog && position.is_none()), "an open dialog keeps its desktop position");
        }
        if let Some(fit) = fitted {
            assert_eq!(fit.x, size.x, "the content fit keeps the chosen width");
            assert!(fit.y > 100.0 && fit.y < size.y, "the content fit keeps room for the title, body and buttons: {fit:?}");
        }
        if index == 3 {
            assert!(fitted.is_none(), "Layer Style keeps its explicit opening height");
        }
        if index == 5 {
            assert!(placed.height() < size.y - 32.0, "Pattern Fill removes the unused space between the preview and the buttons");
        }

        windows.borrow_mut().0 = true;
        crate::testing::run_ui(&ctx, root_input(Some((dialog, placed))), |ui| super::run(&mut app, ui));
        windows.borrow_mut().1.clear();
        assert!(!app.framework.dialogs.shows_modal(), "the native Close ends the modal");
        crate::testing::run_ui(&ctx, root_input(None), |ui| super::run(&mut app, ui));
        assert!(windows.borrow().1.is_empty(), "a closed dialog leaves no window behind");
        windows.borrow_mut().0 = false;
    }
    assert!(app.discard.is_none(), "closing the prompt cancels the pending close");
    assert!(app.session.active().is_some_and(|doc| doc.is_dirty()), "the cancelled close preserves unsaved work");
}
