use craft::host::target::{Backend, Os, Runtime, WindowKind};
use craft::window::desktop::Desktop;
use craft::window::policy::{TitleBarPref, decide};
use egui::{ViewportCommand, ViewportId, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;

use crate::PhotocraftApp;

/// The window size most trials use, in points.
const WINDOW: egui::Vec2 = vec2(1100.0, 600.0);

/// The whole app in a window of `size` points at `pixels_per_point` whose frame the app draws (the Windows decision),
/// with `setup` run on the app before the first frame.
fn integrated_app(size: egui::Vec2, pixels_per_point: f32, setup: impl FnOnce(&mut PhotocraftApp) + 'static) -> Harness<'static, Box<PhotocraftApp>> {
    let mut setup = Some(setup);
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(pixels_per_point).with_max_steps(64).build_eframe(move |cc| {
        let desktop = Desktop::detect(Backend::X11);
        let decision = decide(Os::Windows, Runtime::Native, Backend::X11, &desktop, WindowKind::Main, TitleBarPref::Integrated, None);
        PhotocraftApp::setup_window(&cc.egui_ctx, Default::default(), decision, None);
        let mut session = photocraft_engine::Session::new();
        session.edit_prefs(|p| p.general.auto_show_home_screen = false);
        let mut app = PhotocraftApp::with_context(cc.egui_ctx.clone(), session, crate::Services::default());
        if let Some(setup) = setup.take() {
            setup(&mut app);
        }
        app
    });
    h.run_steps(4);
    h
}

/// The viewport commands the root window got over `steps` frames.
fn commands(h: &mut Harness<'static, Box<PhotocraftApp>>, steps: usize) -> Vec<ViewportCommand> {
    let mut all = Vec::new();
    for _ in 0..steps {
        h.step();
        if let Some(viewport) = h.output().viewport_output.get(&ViewportId::ROOT) {
            all.extend(viewport.commands.iter().cloned());
        }
    }
    all
}

fn with_unsaved_work(app: &mut PhotocraftApp) {
    app.run("file.new", json!({"width": 8, "height": 8})).unwrap();
    app.run("layer.new.layer", json!({})).unwrap();
}

/// The Close caption runs File › Exit, which asks about unsaved work. After the window's GPU device is lost, the
/// prompt could never be drawn, so Close quits at once.
#[test]
fn the_close_caption_asks_about_unsaved_work_unless_the_device_is_lost() {
    let mut h = integrated_app(WINDOW, 1.0, with_unsaved_work);
    h.get_by_label("Close").click();
    let asks = commands(&mut h, 6);
    assert!(!asks.iter().any(|c| matches!(c, ViewportCommand::Close)), "a window that can draw asks first: {asks:?}");
    assert!(!h.state().framework.dialogs.is_empty(), "the discard prompt is open");

    let mut lost = integrated_app(WINDOW, 1.0, |app| {
        with_unsaved_work(app);
        app.window_lost = true;
    });
    lost.get_by_label("Close").click();
    let quits = commands(&mut lost, 6);
    assert!(quits.iter().any(|c| matches!(c, ViewportCommand::Close)), "{quits:?}");
    assert!(lost.state().framework.dialogs.is_empty(), "no prompt opened");
}

/// The whole app with the menu bar set as given.
fn whole_app(menu_bar: bool) -> Harness<'static, Box<PhotocraftApp>> {
    integrated_app(WINDOW, 1.0, move |app| app.ui.panels.menu_bar = menu_bar)
}

/// An app that embeds the UI can hide the menu bar; it is on by default. The dock's panels stay either way, and no
/// separate rail of panel icons exists: the dock's own column of icons holds them.
#[test]
fn the_menu_bar_follows_its_panel_flag() {
    assert!(crate::state::Panels::default().menu_bar);

    for menu_bar in [true, false] {
        let h = whole_app(menu_bar);
        assert_eq!(h.query_by_label("File").is_some(), menu_bar, "the title bar's menus are drawn with the flag");
        assert!(h.query_by_label("Color & Swatches").is_none(), "no panel rail is drawn (menu bar {menu_bar})");
        assert!(h.query_all_by_label("Layers").next().is_some(), "the dock itself stays (menu bar {menu_bar})");
    }
}

#[test]
fn menus_use_the_themes_button_highlights_and_pro_popups_use_the_accent() {
    use crate::theme::AppTheme;
    use egui::accesskit::Role;

    fn has_highlight(shape: &egui::Shape, bounds: egui::Rect, color: egui::Color32, radius: egui::CornerRadius) -> bool {
        match shape {
            egui::Shape::Rect(fill) => {
                fill.fill == color && fill.corner_radius == radius && bounds.expand(1.0).contains_rect(fill.rect) && fill.rect.area() > bounds.area() * 0.8
            }
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| has_highlight(shape, bounds, color, radius)),
            egui::Shape::PaintChunk(shapes) => shapes.iter().any(|clipped| has_highlight(&clipped.shape, bounds, color, radius)),
            _ => false,
        }
    }

    for theme in [AppTheme::soft_dark(), AppTheme::soft_light(), AppTheme::pro(), AppTheme::studio_light()] {
        let tokens = theme.tokens();
        let id = theme.id().clone();
        let radius = egui::CornerRadius::same(tokens.radius_sm as u8);
        let mut h = integrated_app(WINDOW, 1.0, move |app| {
            let ctx = app.ctx().clone();
            app.set_theme(&ctx, theme);
        });
        h.get_by_role_and_label(Role::MenuItem, "File").hover();
        h.run_steps(4);
        let file = h.get_by_role_and_label(Role::MenuItem, "File").rect();
        assert!(h.output().shapes.iter().any(|clipped| has_highlight(&clipped.shape, file, tokens.hover, radius)), "{id:?}: hovered title");

        h.get_by_role_and_label(Role::MenuItem, "File").click();
        h.run_steps(4);
        h.get_by_role_and_label(Role::MenuItem, "New…").hover();
        h.run_steps(4);
        let new = h.get_by_role_and_label(Role::MenuItem, "New…").rect();
        assert!(h.output().shapes.iter().any(|clipped| has_highlight(&clipped.shape, file, tokens.hover, radius)), "{id:?}: open title");
        let (color, row_radius) = if tokens.pro { (tokens.accent, egui::CornerRadius::ZERO) } else { (tokens.hover, radius) };
        assert!(h.output().shapes.iter().any(|clipped| has_highlight(&clipped.shape, new, color, row_radius)), "{id:?}: hovered popup row");
    }
}

#[test]
fn home_title_bar_switches_appearance_and_workspace() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT as _;
    use photocraft_engine::prefs::AppearanceMode;

    let mut h = integrated_app(WINDOW, 1.0, |app| {
        app.session.edit_prefs(|prefs| {
            prefs.general.auto_show_home_screen = true;
            prefs.interface.appearance_mode = AppearanceMode::Dark;
        });
    });
    assert!(h.state_mut().home_screen_up());
    let appearance = h.get_by_role_and_label(Role::Button, "Appearance Mode").rect();
    let workspace = h.get_by_role_and_label(Role::Button, "Essentials").rect();
    let close = h.get_by_label("Close").rect();
    assert!(appearance.right() <= workspace.left() && workspace.right() <= close.left());
    assert!((appearance.center().y - workspace.center().y).abs() < 1.0, "the controls share the title bar's centerline");
    assert!(h.query_by_label_contains("Search commands").is_none(), "no command search button");

    for mode in [AppearanceMode::Light, AppearanceMode::Dark] {
        h.get_by_role_and_label(Role::Button, "Appearance Mode").click();
        h.run_steps(6);
        assert_eq!(h.state().session.prefs().interface.appearance_mode, mode);
        assert_eq!(h.state().ui.theme.is_dark(), mode == AppearanceMode::Dark);
    }

    h.get_by_role_and_label(Role::Button, "Essentials").click();
    h.run_steps(6);
    h.get_by_role_and_label(Role::MenuItem, "Painting").click();
    h.run_steps(6);
    assert_eq!(h.state().workspaces.set.current, "painting");
    assert!(h.query_by_role_and_label(Role::Button, "Painting").is_some());
}

#[test]
fn the_title_bar_workspace_uses_the_live_language_and_centers_its_menu() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT as _;

    let mut h = integrated_app(WINDOW, 1.0, |app| {
        app.session.edit_prefs(|prefs| {
            prefs.general.auto_show_home_screen = true;
            prefs.interface.language = "en".into();
        });
    });
    assert!(h.query_by_role_and_label(Role::Button, "Essentials").is_some());
    h.state_mut().run("prefs.set", json!({"path": "interface.language", "value": "zh-hans"})).expect("switch to Simplified Chinese");
    h.run_steps(6);

    let opener = h.get_by_role_and_label(Role::Button, "基本功能");
    let button = opener.rect();
    opener.click();
    h.run_steps(6);
    let photography = h.get_by_role_and_label(Role::MenuItem, "摄影");
    let row = photography.rect();
    assert!(row.top() > button.bottom(), "padded menu rows are below the opener");
    assert!((row.center().x - button.center().x).abs() < 4.0, "the menu is centered under the opener");
    for label in ["图形与网页", "重置“基本功能”", "新建工作区…", "删除工作区…"] {
        assert!(h.query_by_label(label).is_some(), "the workspace menu shows {label}");
    }
    photography.click();
    h.run_steps(6);
    assert_eq!(h.state().workspaces.set.current, "photography");
    assert!(h.query_by_role_and_label(Role::Button, "摄影").is_some());

    crate::workspace_ui::save(h.state_mut(), "Workspace").expect("save a custom workspace with an English name");
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::Button, "Workspace").is_some(), "custom workspace names stay as entered");
}

/// Where `text` was painted in the last frame, and whether it was cut.
fn painted(h: &Harness<'static, Box<PhotocraftApp>>, text: &str) -> Option<(egui::Rect, bool)> {
    fn find(shape: &egui::Shape, text: &str) -> Option<(egui::Rect, bool)> {
        match shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some((shape.visual_bounding_rect(), shape.galley.elided)),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
            egui::Shape::PaintChunk(shapes) => shapes.iter().map(|clipped| &clipped.shape).find_map(|shape| find(shape, text)),
            _ => None,
        }
    }
    h.output().shapes.iter().find_map(|clipped| find(&clipped.shape, text))
}

/// #15533: in a 1600 × 1000 px window at 125 % (1280 × 800 pt), the menu bar takes its titles' width and leaves the
/// rest of the row to the document title: Help is a menu-bar title, and the title is drawn whole, right of it.
#[test]
fn the_document_title_is_drawn_after_the_last_menu_at_125_percent() {
    use egui_kittest::kittest::NodeT as _;
    let mut h = integrated_app(vec2(1280.0, 800.0), 1.25, |app| {
        app.run("file.new", json!({"width": 8, "height": 8})).unwrap();
    });
    h.run_steps(2);
    let help = h.query_all_by_label("Help").find(|n| n.accesskit_node().role() == egui::accesskit::Role::MenuItem).map(|n| n.rect());
    let help = help.expect("Help is a title of the menu bar, not a row of its \"…\" menu");
    let title = super::title_text(h.state());
    let (drawn, cut) = painted(&h, &title).unwrap_or_else(|| panic!("the document title {title:?} is painted"));
    assert!(drawn.left() > help.right(), "the document title {drawn:?} lies after Help {help:?}");
    assert!(!cut, "the document title is whole");
}
