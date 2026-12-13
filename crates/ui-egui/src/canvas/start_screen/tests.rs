//! The Home screen places navigation in a left rail beside the content, community text at the bottom of the rail and the app
//! title above the page.
use crate::PhotocraftApp;
use craft::ui::contract::{Props as _, Show as _};
use egui::accesskit::Role;
use egui::epaint::Shape;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

type H = Harness<'static, Box<PhotocraftApp>>;

const DROP_HINT: &str = "Drop an image or PSD anywhere to open it.";
const COMMUNITY: &str = "企鹅交流群：869804644";

fn harness(width: f32) -> H {
    let app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
    let mut h = Harness::builder()
        .with_size(egui::vec2(width, 700.0))
        .with_max_steps(64)
        .with_context(app.ctx().clone())
        .build_ui_state(|ui, app: &mut Box<PhotocraftApp>| super::start_screen(app, ui), app);
    PhotocraftApp::setup_context(&h.ctx, Default::default());
    h.run_steps(4);
    h
}

/// The rectangle of the first node labelled `label`.
fn rect(h: &H, label: &str) -> egui::Rect {
    h.query_all_by_label(label).next().unwrap_or_else(|| panic!("{label} is shown")).rect()
}

#[test]
fn home_and_the_community_label_sit_in_a_rail_left_of_the_content_at_desktop_width() {
    let h = harness(1100.0);
    let hint = rect(&h, DROP_HINT);
    let title = rect(&h, crate::native_menu::APP_NAME);
    let new_button = h.get_by_role_and_label(Role::Button, "New…").rect();
    assert!((title.center().y - new_button.center().y).abs() <= 1.0, "the title and New share a row: {title:?}, {new_button:?}");
    let community = h.get_by_role_and_label(Role::Label, COMMUNITY).rect();
    for (label, bounds) in [("Home", rect(&h, "Home")), (COMMUNITY, community)] {
        assert!(bounds.right() <= hint.left(), "{label} {bounds:?} must be in the rail left of the drop hint {hint:?}");
        assert!(bounds.right() <= title.left(), "{label} {bounds:?} must be left of the title {title:?}");
    }
    let middle = h.ctx.content_rect().center().y;
    assert!(rect(&h, "Home").bottom() < middle, "Home sits near the top of the rail");
    assert!(community.top() > middle, "community text sits at the bottom of the rail");
    for label in ["Learn", "Website", "Discord", "GitHub"] {
        assert!(h.query_all_by_label(label).next().is_none(), "{label} is absent from Home");
    }
    assert!(title.bottom() <= hint.top(), "the title is above the page");
}

#[test]
fn narrow_home_keeps_the_community_label_in_the_page() {
    let h = harness(580.0);
    let community = h.get_by_role_and_label(Role::Label, COMMUNITY).rect();
    assert!(community.top() >= rect(&h, DROP_HINT).bottom());
}

/// The first recent card on a Home screen `width` points wide, with six recent files.
fn recent_card(width: f32) -> egui::Rect {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
    for n in 1..=6 {
        app.push_recent(&format!("/tmp/photocraft-home/card-{n}.png"));
    }
    let mut h = Harness::builder()
        .with_size(egui::vec2(width, 700.0))
        .with_max_steps(64)
        .with_context(app.ctx().clone())
        .build_ui_state(|ui, app: &mut Box<PhotocraftApp>| super::start_screen(app, ui), app);
    PhotocraftApp::setup_context(&h.ctx, Default::default());
    h.run_steps(4);
    rect(&h, "card-6.png")
}

/// #16172: the recent cards keep one size, as many to a row as fit, as before the framework move; they do not grow
/// to fill a wider window.
#[test]
fn recent_cards_keep_one_size_in_a_wider_window() {
    let (narrow, wide) = (recent_card(1100.0), recent_card(1600.0));
    let (narrow, wide) = (narrow.width(), wide.width());
    assert!((narrow - wide).abs() < 1.0, "a card is {narrow} points wide at 1100 and {wide} at 1600");
    assert!(wide < 300.0, "a card is a card, not a share of the row: {wide}");
}

#[test]
fn recent_card_is_taller_than_wide_for_the_preview_and_metadata() {
    let card = recent_card(1100.0);
    assert!(card.height() > card.width(), "{card:?}");
}

fn count_shapes(output: &egui::FullOutput, predicate: impl Fn(&Shape) -> bool) -> usize {
    fn count(shape: &Shape, predicate: &impl Fn(&Shape) -> bool) -> usize {
        match shape {
            Shape::Vec(nested) => nested.iter().map(|shape| count(shape, predicate)).sum(),
            Shape::PaintChunk(nested) => nested.iter().map(|shape| count(&shape.shape, predicate)).sum(),
            shape => usize::from(predicate(shape)),
        }
    }
    output.shapes.iter().map(|shape| count(&shape.shape, &predicate)).sum()
}

#[test]
fn one_divider_separates_the_home_title_and_recent_files() {
    let mut h = harness(1100.0);
    h.state_mut().push_recent("/tmp/photocraft-home/sample.psd");
    h.run_steps(4);
    let title = rect(&h, crate::native_menu::APP_NAME);
    let card = rect(&h, "sample.psd");
    let start = title.left();
    let lines = count_shapes(h.output(), |shape| {
        let Shape::LineSegment { points: [a, b], stroke } = shape else { return false };
        stroke.color.a() > 0
            && (a.y - b.y).abs() < 0.1
            && (a.x.min(b.x) - start).abs() < 2.0
            && (a.x - b.x).abs() > 2.0 * card.width()
            && a.y >= title.bottom() - 1.0
            && a.y < card.top()
    });
    assert_eq!(lines, 1);
}

#[test]
fn selecting_a_recent_card_outlines_the_card_without_framing_its_picture() {
    use craft::ui::runtime::env::with_env;
    use craft::ui::tile_grid::{PreviewFileCards, Tile};

    let ctx = egui::Context::default();
    PhotocraftApp::setup_context(&ctx, Default::default());
    let mut h = Harness::builder().with_context(ctx).with_size(egui::vec2(600.0, 400.0)).build_ui(|ui| {
        with_env(
            ui,
            |scope| {
                scope.values.set(PreviewFileCards(true));
            },
            |ui| {
                Tile::new("sample.psd").card().selected(true).show(ui);
            },
        );
    });
    h.run_steps(4);
    let card = h.get_by_label("sample.psd").rect();
    let border = |picture: bool| {
        count_shapes(h.output(), |shape| {
            let Shape::Rect(r) = shape else { return false };
            r.stroke.width > 0.0
                && r.stroke.color.a() > 0
                && r.rect.width() > 0.85 * card.width()
                && card.expand(6.0).contains_rect(r.rect)
                && ((r.rect.height() < 0.9 * card.height()) == picture)
        })
    };
    assert!(border(false) > 0, "selection shows on the card");
    assert_eq!(border(true), 0, "no secondary outline around the preview");
}
