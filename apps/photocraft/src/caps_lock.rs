//! Caps Lock state, read from the OS once per frame so the canvas can show the precise crosshair
//! for painting tools whatever the cursor preference (Photoshop's ⇪ behaviour, #1758).
//!
//! winit and egui have no Caps Lock key or modifier — `egui::Key` has no variant, `Modifiers` no
//! field, and egui-winit's `key_from_named_key` drops the `NamedKey::CapsLock` key event before it
//! reaches the app. The window polls the toggle through Windows' GetKeyState.

use photocraft_ui_egui::CapsLockFn;

pub fn service(_cc: &eframe::CreationContext<'_>) -> Option<CapsLockFn> {
    Some(Box::new(|| {
        let (_, toggled) = winsafe::GetKeyState(winsafe::co::VK::CAPITAL);
        toggled
    }))
}
