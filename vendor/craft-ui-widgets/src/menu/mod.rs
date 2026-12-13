//! Menu presets with `MenuItem` rows, menu-bar keys and mnemonics.

mod alternate;
pub mod bar;
pub(crate) mod edit;
pub(crate) mod icon_row;
pub(crate) mod item;
#[doc(hidden)]
pub mod level;
pub(crate) mod panel;
pub(crate) mod popup;
pub(crate) mod radial;
pub mod search;
#[cfg(feature = "suite")]
pub(crate) mod stories;
mod words;

pub use alternate::Alternate;
pub use bar::{MenuBar, MenuBarOutput, MenuBarStyle, MenuHelp, MenuTitle, MenuTitleLook, MenuTitlePad};
pub(crate) use edit::text_menu;
pub use edit::{EditMenu, EditMenuOutput};
pub use icon_row::{MenuIcon, MenuIconRow, MenuIconRowOutput};
pub use item::{ContextMenuShortcuts, MenuIcons, MenuItem, MenuItemOutput, MenuItemStyle, MenuShortcut, MenuShortcutType};
pub use level::ValueMark;
pub use panel::{GroupItem, PanelMenu, PanelMenuOutput, PanelRow};
#[doc(hidden)]
pub use popup::entry_rows;
#[doc(hidden)]
pub use popup::layer;
pub(crate) use popup::pick_values_from;
pub use popup::{Menu, MenuOutput, MenuPick, MenuRow, MenuStep, MenuStyle, menu_rows};
pub use radial::{
    BUTTON_IN_CONTROLS, MAX_ITEMS, RADIUS_IN_CONTROLS, RadialItem, RadialMenu, RadialMenuStyle, RadialOutput, RadialRing, RingHit, caption_rect,
    fit_center, hit, nearest_enabled, sector, slot_angle, slot_direction,
};
pub use search::{HelpEntry, SearchIndex, SearchWords, Synonyms, rank};
pub use words::MenuWords;

use crate::style::{StyleColor, StyleCx, SurfaceLook};
use craft_theme::{Flags, Rgba, Stateful, ensure_contrast, over, text_contrast_min};

/// An app's menu highlights. Omitted styles use the framework theme's highlights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, crate::runtime::env::EnvValue, crate::contract::MemoProps)]
#[env(style)]
pub struct MenuHighlights {
    /// The menu bar's titles.
    pub title: Option<MenuHighlight>,
    /// Rows in a popup menu.
    pub row: Option<MenuHighlight>,
    /// Options in a picker list.
    pub option: Option<MenuHighlight>,
}

/// A menu highlight's fill colours (straight sRGBA) and corner radius in points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, crate::contract::MemoProps)]
pub struct MenuHighlight {
    /// The hovered or open title, or the active or open row.
    pub hover: [u8; 4],
    /// The press fill of a title. Popup rows follow the menu's active-row navigation.
    pub pressed: Option<[u8; 4]>,
    /// The current choice in a popup menu or picker list that marks it with a fill.
    pub selected: Option<[u8; 4]>,
    /// Corner radius in points.
    pub radius: u8,
}

impl MenuHighlight {
    pub(crate) fn surface(self, cx: &StyleCx<'_>, mut surface: SurfaceLook) -> SurfaceLook {
        let hover = cx.color(Rgba(self.hover));
        for (mask, fill) in &mut surface.fill.when {
            if mask.0.contains(Flags::SELECTED) {
                if let Some(selected) = self.selected {
                    *fill = cx.color(Rgba(selected));
                }
            } else {
                *fill = hover;
            }
        }
        if let Some(pressed) = self.pressed {
            surface.fill.off.hover = hover;
            surface.fill.off.pressed = cx.color(Rgba(pressed));
        }
        surface.radius(egui::CornerRadius::same(self.radius))
    }

    pub(crate) fn ink(
        self,
        cx: &StyleCx<'_>,
        mut ink: Stateful<StyleColor>,
        surface: &SurfaceLook,
        base: Rgba,
        backdrop: Rgba,
    ) -> Stateful<StyleColor> {
        let min = text_contrast_min(cx.contrast());
        let readable = |fill: StyleColor| cx.color(ensure_contrast(base, over(fill.egui().into(), backdrop), min));
        for (mask, color) in &mut ink.when {
            if let Some((_, fill)) = surface.fill.when.iter().find(|(flags, _)| *flags == *mask) {
                *color = readable(*fill);
            }
        }
        if self.pressed.is_some() {
            ink.off.hover = readable(surface.fill.off.hover);
            ink.off.pressed = readable(surface.fill.off.pressed);
        }
        ink
    }
}
