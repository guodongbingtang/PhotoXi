//! Apply PhotoXi's frame to each native Windows dialog.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError, Weak},
};

use eframe::ViewportWindowKey;
use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use egui::{Context, RawInput, ViewportId};
use winit::platform::windows::WindowExtWindows;
use winit::window::Window;
use winsafe::{DwmAttr, HDC, HRGN, HWND, RECT, SIZE, SysResult, co, guard::DeleteObjectGuard, prelude::Handle};

#[derive(Default)]
pub struct DialogCorners {
    windows: Mutex<HashMap<ViewportId, NativeWindow>>,
}

struct NativeWindow {
    key: ViewportWindowKey,
    window: Weak<Window>,
    hwnd: HWND,
    applied: Option<Shape>,
    borderless: bool,
}

impl eframe::ViewportHooks for DialogCorners {
    fn window_attached(&self, key: ViewportWindowKey, window: Weak<Window>) {
        let viewport = key.viewport_id();
        if viewport == ViewportId::ROOT {
            return;
        }
        let Some(attached) = window.upgrade() else { return };
        let Ok(handle) = attached.window_handle() else { return };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
        if let Some(hwnd) = find_window(handle.hwnd.get()) {
            self.windows.lock().unwrap_or_else(PoisonError::into_inner).insert(viewport, NativeWindow { key, window, hwnd, applied: None, borderless: false });
        }
    }

    fn window_detached(&self, key: ViewportWindowKey) {
        let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        if windows.get(&key.viewport_id()).is_some_and(|window| window.key == key) {
            windows.remove(&key.viewport_id());
        }
    }

    fn raw_input(&self, ctx: &Context, input: &mut RawInput) {
        let viewport = input.viewport_id;
        let Some(radius) = photocraft_ui_egui::os_window::dialog_corner_radius(ctx, viewport) else { return };
        let mut windows = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(window) = windows.get_mut(&viewport) else { return };
        if !window.borderless
            && let Some(native) = window.window.upgrade()
        {
            // Winit reserves a one-pixel top non-client strip for its undecorated shadow.
            native.set_undecorated_shadow(false);
            // Also suppress the compositor's border on Windows 11.
            native.set_border_color(None);
            window.borderless = true;
        }
        let Some(shape) = Shape::current(&window.hwnd, f32::from(radius) * ctx.zoom_factor()) else { return };
        if window.applied != Some(shape) && shape.apply(&window.hwnd).is_ok() {
            window.applied = Some(shape);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Square,
    Rounded { outer: RECT, visible: RECT, diameter: i32 },
}

impl Shape {
    fn current(hwnd: &HWND, radius: f32) -> Option<Self> {
        if radius == 0.0 {
            return Some(Self::Square);
        }
        if hwnd.IsIconic() {
            return None;
        }
        let screen = hwnd.GetWindowRect().ok()?;
        let outer = RECT { left: 0, top: 0, right: screen.right.saturating_sub(screen.left), bottom: screen.bottom.saturating_sub(screen.top) };
        if outer.right <= 0 || outer.bottom <= 0 {
            return None;
        }
        let visible = match hwnd.DwmGetWindowAttribute(co::DWMWA::EXTENDED_FRAME_BOUNDS) {
            Ok(DwmAttr::ExtendedFrameBounds(frame)) => {
                let left = frame.left.saturating_sub(screen.left).clamp(0, outer.right);
                let top = frame.top.saturating_sub(screen.top).clamp(0, outer.bottom);
                let right = frame.right.saturating_sub(screen.left).clamp(0, outer.right);
                let bottom = frame.bottom.saturating_sub(screen.top).clamp(0, outer.bottom);
                if left < right && top < bottom { RECT { left, top, right, bottom } } else { outer }
            }
            _ => outer,
        };
        let dpi = match hwnd.GetDpiForWindow() {
            0 => 96,
            dpi => dpi,
        };
        let diameter = (2.0 * radius * dpi as f32 / 96.0).round() as i32;
        let diameter = diameter.clamp(1, (visible.right - visible.left).min(visible.bottom - visible.top));
        Some(Self::Rounded { outer, visible, diameter })
    }

    fn apply(self, hwnd: &HWND) -> SysResult<()> {
        match self {
            Self::Square => {
                let _ = hwnd.DwmSetWindowAttribute(DwmAttr::WindowCornerPreference(co::DWMWCP::DONOTROUND));
                hwnd.SetWindowRgn(&HRGN::NULL, true)
            }
            Self::Rounded { outer, visible, diameter } => {
                let mut region = rounded_region(outer, visible, diameter)?;
                hwnd.SetWindowRgn(&region, true)?;
                // Windows owns the region after SetWindowRgn succeeds.
                let _ = region.leak();
                Ok(())
            }
        }
    }
}

fn rounded_region(outer: RECT, visible: RECT, diameter: i32) -> SysResult<DeleteObjectGuard<HRGN>> {
    // Use a GDI path because winsafe 0.0.29 passes the top edge twice to CreateRoundRectRgn.
    let dc = HDC::NULL.CreateCompatibleDC()?;
    dc.SetGraphicsMode(co::GM::ADVANCED)?;
    dc.BeginPath()?;
    dc.RoundRect(visible, SIZE { cx: diameter, cy: diameter })?;
    dc.EndPath()?;
    let rounded = dc.PathToRegion()?;
    if outer == visible {
        return Ok(rounded);
    }
    // Clip only the visible corners and keep any invisible Windows resize margins.
    let cutouts = HRGN::CreateRectRgn(visible)?;
    cutouts.CombineRgn(&cutouts, &rounded, co::RGN::DIFF)?;
    let region = HRGN::CreateRectRgn(outer)?;
    region.CombineRgn(&region, &cutouts, co::RGN::DIFF)?;
    Ok(region)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_rounds_the_visible_corners_and_preserves_resize_margins() {
        let outer = RECT { left: 0, top: 0, right: 400, bottom: 300 };
        let visible = RECT { left: 7, top: 0, right: 393, bottom: 293 };
        let region = rounded_region(outer, visible, 24).unwrap();
        for (x, y) in [(7, 0), (392, 0), (7, 292), (392, 292)] {
            assert!(!region.PtInRegion(x, y));
        }
        for (x, y) in [(200, 0), (200, 292), (7, 150), (392, 150), (2, 150), (397, 150), (200, 297)] {
            assert!(region.PtInRegion(x, y));
        }
    }
}

fn find_window(target: isize) -> Option<HWND> {
    let mut found = None;
    let _ = winsafe::EnumWindows(|hwnd| {
        if hwnd.ptr() as isize == target {
            found = Some(hwnd);
            false
        } else {
            true
        }
    });
    found
}
