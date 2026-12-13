use craft::behavior::IconId;
use craft::behavior::overlay::Align;
use craft::ui::buttons::{Button, ButtonFrame, IconButton};
use craft::ui::contract::{Pad, PopupKind, Props as _, Show as _, Sizing, Trigger};
use craft::ui::menu::Menu;
use craft::ui::shell::{Title, TitleBar};
use craft::ui::style::StyleCx;
use photocraft_engine::prefs::AppearanceMode;
use serde_json::json;

use super::{PhotocraftApp, brand};

// ----------------------------------------------------------------------------- title bar

/// The app's top bar holds the brand mark, menus, document title, appearance toggle and workspace switcher.
/// The framework `TitleBar` follows the window's frame: with the app's own frame (Windows and Linux) it is also the
/// window's title bar and the caption buttons take its ends; with the system's frame it shows the content and no title.
pub fn title_bar(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let dark = match app.session.prefs().interface.appearance_mode {
        AppearanceMode::Auto => app.ui.theme.is_dark(),
        AppearanceMode::Dark => true,
        AppearanceMode::Light => false,
    };
    let (icon, mode, next) = if dark { ("moon", tl!("Dark"), AppearanceMode::Light) } else { ("sun", tl!("Light"), AppearanceMode::Dark) };
    let appearance = tl!("Appearance Mode");
    let set = &app.workspaces.set;
    let workspace = tl!("Workspace");
    let current = crate::workspace_ui::current_label(set).to_owned();
    let workspaces = crate::workspace_ui::switcher_entries(set);
    let switcher_width = StyleCx::with_root(ui.ctx(), |cx| cx.tokens.size.length.strip + 2.0 * cx.tokens.space.pad.regular);
    let mut toggle_appearance = false;
    let mut workspace_pick = None;
    let out = TitleBar::new().popups_below().show_titled(
        ui,
        Title::new(title_text(app)),
        |ui, _| {
            brand::mark().show(ui);
            // With the macOS menu bar the menus are at the top of the screen instead.
            if app.services.native_menu.is_none() {
                crate::menus::menu_bar(app, ui);
            }
        },
        |ui, _| {
            let centered = ui.layout().with_cross_align(egui::Align::Center);
            ui.with_layout(centered, |ui| {
                let toggle = IconButton::new(IconId::new(icon))
                    .label(appearance.to_owned())
                    .description(mode.to_owned())
                    .tooltip(format!("{appearance} ({mode})"))
                    .show(ui);
                toggle_appearance |= toggle.clicked();
                let switcher = ui
                    .scope(|ui| {
                        ui.set_max_width(ui.available_width().min(switcher_width));
                        Button::new(current.clone())
                            .description(workspace)
                            .tooltip(current.clone())
                            .trailing_icon(IconId::new("chevron_down"))
                            .frame(ButtonFrame::Dropdown)
                            .popup(PopupKind::Menu)
                            .sizing(Sizing::FillWidth)
                            .show(ui)
                    })
                    .inner;
                if let Some(pick) = Menu::new(workspace)
                    .pad(Pad::Regular)
                    .opened_by(&switcher.response, Trigger::Press)
                    .align_to_opener(Align::Center)
                    .pick(ui, &workspaces)
                    .picked
                {
                    workspace_pick = Some(pick);
                }
            });
        },
    );
    if toggle_appearance && app.run("prefs.set", json!({"path": "interface.appearanceMode", "value": next.name()})).is_ok() {
        crate::prefs_ui::sync_appearance(app, ui.ctx());
    }
    if let Some(pick) = workspace_pick
        && let Err(message) = crate::menus::invoke(app, ui.ctx(), &pick.command(), json!({}))
    {
        app.ui.status = message;
        app.ui.status_error = true;
    }
    // The bar never closes the window: File › Exit asks about unsaved work first.
    if out.close_requested {
        let _ = crate::menus::invoke(app, ui.ctx(), "file.exit", json!({}));
    }
}

/// The title the bar shows: the active document's name with a dot when it has unsaved changes, or the app name with
/// no document open. With Preferences › Interface › Show File Name In Title off, the file name drops out and the app
/// name (and the dot) remains, since the tabs already name the file (#5037). A Copyrighted document's title starts
/// with the tab's "© ", whether the name shows or not (#13993).
pub(crate) fn title_text(app: &PhotocraftApp) -> String {
    title_text_for(app, crate::os_window::identity())
}

fn title_text_for(app: &PhotocraftApp, identity: crate::os_window::LaunchIdentity) -> String {
    let active = app.session.active();
    let document = active.map(|d| (d.doc.name.as_str(), d.is_dirty()));
    let mark = active.map(|d| crate::canvas::tabs::copyright_prefix(app, d)).unwrap_or_default();
    crate::channel_titles::drawn_title(
        crate::os_window::name_for(identity),
        document,
        app.session.prefs().interface.show_file_name_in_title,
        identity == crate::os_window::LaunchIdentity::NightlyV1,
        mark,
    )
}

/// The OS window title retains its channel through document/dirty/preference changes.
/// Stable formatting is unchanged; Nightly never falls back to the stable brand name. A Copyrighted
/// document's name, or the app name standing in for it, carries the tab's "© " prefix (#13993).
pub fn window_title(app: &PhotocraftApp) -> String {
    window_title_for(app, crate::os_window::identity())
}

fn window_title_for(app: &PhotocraftApp, identity: crate::os_window::LaunchIdentity) -> String {
    let active = app.session.active();
    let document = active.map(|d| (d.doc.name.as_str(), d.is_dirty()));
    let mark = active.map(|d| crate::canvas::tabs::copyright_prefix(app, d)).unwrap_or_default();
    crate::channel_titles::os_title(crate::os_window::name_for(identity), document, app.session.prefs().interface.show_file_name_in_title, mark)
}

#[cfg(test)]
mod tests;
