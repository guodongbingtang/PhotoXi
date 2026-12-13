//! The Home screen: the framework start page with PhotoCraft's recent files, links and drop hint, and the Home rule
//! the options bar's button, the rail's Home link and `window.home` share.

use craft::behavior::IconId;
use craft::ui::contract::{Bind, Gap, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, HeadingButtonRow, Icon, Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::Row;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::{Env, Label, with_env};
use craft::ui::runtime::overlay::{self, OpenFilter};
use craft::ui::sections::FixedSectionRule;
use craft::ui::shell::{StartAction, StartLink, StartPlace, StartScreen};
use craft::ui::style::{Ink, TypeRole};
use craft::ui::tile_grid::{PreviewFileCards, card_picture_side};

use super::PhotocraftApp;

/// Recent files listed on the Home screen.
const HOME_RECENT: usize = 11;

/// The 184-point card encloses a 182 by 168 point preview.
const HOME_PREVIEW: (u16, u16) = (182, 168);

/// The Home screen in the document area. The recent list is empty on the web, which has no paths to reopen, and with
/// Show Home Recent Files off.
pub(super) fn start_screen(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let show_recent = !cfg!(target_arch = "wasm32") && app.session.prefs().interface.show_home_recent_files;
    let recent = if show_recent { crate::home_recent_ui::recent_files(app, HOME_RECENT) } else { Vec::new() };
    let thumbs = crate::home_recent_ui::thumbnails(&ctx);
    // The source reads the app, so the page binds copies of the view and the sort and they are written back after.
    let (mut view, mut sort) = (app.ui.chrome.home_recent_view, app.ui.chrome.home_recent_sort);
    let links = links();
    let room = ui.available_rect_before_wrap();
    // Match the Home rail's desktop breakpoint. Short rooms put the text in the scrollable page.
    let pin_community = room.width() >= 640.0 && room.height() >= 300.0 && room.height().is_finite();
    let zoom = f32::from(HOME_PREVIEW.0) / card_picture_side(ui).max(1.0);
    let actions = with_env(
        ui,
        |scope| {
            scope.values.set(PreviewFileCards(true));
            scope.values.set(HeadingButtonRow(125));
            // The Home title already has a divider above its first section.
            scope.values.set(FixedSectionRule::Hidden);
        },
        |ui| {
            let source = crate::home_recent_ui::source(app, &ctx);
            let page = StartScreen::new(Bind::bound(&mut view), Bind::bound(&mut sort), &recent)
                .thumbnails(&thumbs, &source)
                .links(&links[..])
                .home_layout(Label::from(crate::native_menu::APP_NAME), &[])
                .max_recent(HOME_RECENT)
                .card_zoom(zoom)
                .picture_aspect(HOME_PREVIEW.0, HOME_PREVIEW.1)
                .drop_hint(Label::from(tl!("Drop an image or PSD anywhere to open it.")));
            if pin_community {
                let shown = page.show(ui);
                community_footer(ui, room);
                shown.actions
            } else {
                page.section(StartPlace::AfterSections, |ui, _| community_label(ui)).show(ui).actions
            }
        },
    );
    app.ui.chrome.home_recent_view = view;
    app.ui.chrome.home_recent_sort = sort;
    for action in actions {
        // The recent list's own actions and Open; New is the New Document dialog's, Show in Folder the platform's.
        if let StartAction::RevealRecent(path) = &action {
            reveal(app, path);
            continue;
        }
        if crate::home_recent_ui::act(app, &action) {
            continue;
        }
        if action == StartAction::New {
            crate::new_doc_ui::open(app);
        }
    }
    if !app.session.documents().is_empty()
        && !app.dialog_open()
        && !ctx.any_popup_open()
        && !overlay::any_open(&ctx, OpenFilter::Keys)
        && crate::window_keys::take_escape(&ctx)
    {
        app.ui.chrome.home = None;
    }
}

/// Shows a recent file selected in the system file manager; a failure goes to the status line, as the other open
/// errors do. The start screen offers Show in Folder only where the platform can reveal a file.
fn reveal(app: &mut PhotocraftApp, path: &std::path::Path) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(e) = craft::platform::open::reveal(path) {
        app.ui.status = e;
        app.ui.status_error = true;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, path);
}

/// The selected Home entry leaves Home for the open documents.
fn links() -> [StartLink; 1] {
    [StartLink::command(tl!("Home"), Some(IconId::new("home")), "window.home").selected(true)]
}

/// Keeps the community text at the bottom of the desktop rail.
fn community_footer(ui: &mut egui::Ui, room: egui::Rect) {
    let env = Env::of(ui);
    let inset = egui::vec2(36.0, 54.0) + egui::Vec2::splat(env.tokens.space.pad.regular);
    let width = 170.0;
    let left = if env.direction.is_rtl() { room.right() - inset.x - width } else { room.left() + inset.x };
    let rect = egui::Rect::from_min_max(egui::pos2(left, room.center().y), egui::pos2(left + width, room.bottom() - inset.y));
    let mut footer = ui.new_child(egui::UiBuilder::new().id_salt("home-community").max_rect(rect).layout(egui::Layout::bottom_up(egui::Align::Min)));
    footer.shrink_clip_rect(rect);
    community_label(&mut footer);
    footer.add_space(env.tokens.space.gap.tight);
    Divider::horizontal().show(&mut footer);
}

fn community_label(ui: &mut egui::Ui) {
    Row::new().fill_width().gap(Gap::Tight).align(RowAlign::Center).show(ui, |ui, _| {
        Icon::new(IconSpec::svg(IconId::new("link_layers")).ink(Ink::Muted)).show(ui);
        Text::new("企鹅交流群：869804644").role(TypeRole::Label).shade(Shade::Muted).show(ui);
    });
}

/// Shows Home over the open documents, or leaves it for them: the rule of the options bar's Home button, the Home
/// rail's Home link and `window.home`. With no document open it reveals Home over the empty workspace; the selected
/// Home rail link stays on Home.
pub(crate) fn toggle_home(app: &mut PhotocraftApp) {
    let documents = app.session.documents().len();
    if documents == 0 {
        app.ui.chrome.reveal_home(0);
        return;
    }
    let auto = app.session.prefs().general.auto_show_home_screen;
    let up = app.ui.chrome.shows_home(documents, auto);
    app.ui.chrome.home = if up { None } else { Some(documents) };
}

/// What owned Escape before or after the UI ran. Checking both prevents a closing popup or surrendering field from
/// handing the same press to Home.
pub(crate) fn home_escape_blocked(app: &PhotocraftApp, ctx: &egui::Context) -> bool {
    app.dialog_open()
        || ctx.any_popup_open()
        || ctx.text_edit_focused()
        || craft::ui::runtime::focus::keyboard_in_menu(ctx)
        || crate::screen_picker::busy(app)
        || crate::jobs_ui::foreground_save(app).is_some()
}

/// Takes only an unowned Home Escape, after dialogs, menus and text fields had their turn.
pub(crate) fn escape_home(app: &mut PhotocraftApp, ctx: &egui::Context, blocked_before: bool) -> bool {
    if blocked_before || home_escape_blocked(app, ctx) || !app.home_screen_up() || !crate::window_keys::take_escape(ctx) {
        return false;
    }
    app.ui.chrome.dismiss_home(app.session.documents().len());
    ctx.request_repaint();
    true
}

#[cfg(test)]
#[path = "start_screen/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../home_screen_escape_tests.rs"]
mod home_screen_escape_tests;
