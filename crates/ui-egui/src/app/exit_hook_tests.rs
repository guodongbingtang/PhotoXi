use super::*;
use std::cell::Cell;
use std::rc::Rc;

/// The desktop app's exit hook runs in `on_exit`, the one exit path macOS has (its quit ends the
/// process before `run_native` returns), and only once.
#[test]
fn leaving_runs_the_exit_hook_once() {
    let runs = Rc::new(Cell::new(0));
    let counted = runs.clone();
    let services = Services { at_exit: Some(Box::new(move || counted.set(counted.get() + 1))), ..Default::default() };
    let mut app = PhotocraftApp::new(Session::new(), services);
    eframe::App::on_exit(&mut app);
    assert_eq!(runs.get(), 1);
    eframe::App::on_exit(&mut app);
    assert_eq!(runs.get(), 1, "a second exit must not run the hook again");
}

#[test]
fn accepted_close_skips_the_last_editor_frame_but_a_held_close_draws_the_prompt() {
    for dirty in [false, true] {
        let mut app = PhotocraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 8, "height": 8})).unwrap();
        if dirty {
            app.run("layer.new.layer", json!({})).unwrap();
        } else {
            let state = app.session.active_mut().unwrap();
            state.saved_revision = state.revision;
        }
        let ctx = app.ctx().clone();
        let mut raw = egui::RawInput::default();
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        let mut frame = eframe::Frame::_new_kittest();
        let before = app.frame;
        let output = ctx.run_ui(raw, |ui| {
            use eframe::App as _;
            app.logic(ui.ctx(), &mut frame);
            app.ui(ui, &mut frame);
        });
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert_eq!(commands.iter().any(|c| matches!(c, egui::ViewportCommand::CancelClose)), dirty);
        if dirty {
            assert!(app.frame > before, "the editor keeps running while the close is held");
            assert!(app.discard.is_some());
        } else {
            assert_eq!(app.frame, before, "an accepted close skips the editor's frame upkeep");
            assert!(output.shapes.is_empty(), "an accepted close does not build another canvas");
        }
    }
}
