//! The app icon, in Windows (#248).
//!
//! - **Executable:** `build.rs` selects the stable or nightly-only `.ico` (16–256 px) as icon
//!   resource 1, which Explorer, Alt+Tab and an unpinned taskbar button fall back to.
//! - **Window:** [`window_icon`] sets the title-bar and taskbar icon at runtime (Windows
//!   sends `WM_SETICON`).
//! - **Start Menu shortcut (MSI):** the taskbar matches a running window to the shortcut that
//!   launches its executable and shows that shortcut's icon. Windows Installer caches an advertised
//!   shortcut's icon under its `<Icon Id>`, so that id must carry the target's `.exe` extension
//!   (ICE50); an extensionless id showed a blank page on the taskbar. The tests below check it.
//!
//! Stable keeps Windows' implicit AppUserModelID (derived from the executable path), which
//! is what makes that matching work for both the MSI shortcut and the portable exe. Changing
//! stable's ID would also require changing its matching shortcut policy. Nightly is separate:
//! its app bootstrap uses the existing safe Windows bindings to set its persistent channel
//! identity before any native window.

/// Window and taskbar icon.
pub fn window_icon() -> egui::IconData {
    match eframe::icon_data::from_png_bytes(icon_png(crate::build_flavor::COMPILED)) {
        Ok(icon) => icon,
        Err(e) => {
            log::warn!("app icon: {e}");
            egui::IconData::default()
        }
    }
}

fn icon_png(flavor: crate::build_flavor::BuildFlavor) -> &'static [u8] {
    if flavor == crate::build_flavor::BuildFlavor::NightlyV1 {
        include_bytes!("../../../assets/app-icon/photocraft-nightly.png")
    } else {
        include_bytes!("../../../assets/app-icon/photocraft-256.png")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nightly_uses_a_distinct_windows_icon() {
        use crate::build_flavor::BuildFlavor;
        let nightly = icon_png(BuildFlavor::NightlyV1);
        assert_ne!(nightly, icon_png(BuildFlavor::Stable));
        let icon = eframe::icon_data::from_png_bytes(nightly).unwrap();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert!(icon.rgba.chunks(4).any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn nightly_executable_icon_retains_all_six_shell_sizes() {
        let ico = include_bytes!("../../../assets/app-icon/photocraft-nightly.ico");
        assert_ne!(ico.as_slice(), ICO);
        assert_eq!((u16_at(ico, 0), u16_at(ico, 2)), (0, 1));
        let mut sizes = Vec::new();
        for i in 0..u16_at(ico, 4) {
            let entry = 6 + 16 * i;
            let width = if ico[entry] == 0 { 256 } else { usize::from(ico[entry]) };
            let height = if ico[entry + 1] == 0 { 256 } else { usize::from(ico[entry + 1]) };
            assert_eq!(width, height);
            let image = &ico[u32_at(ico, entry + 12)..][..u32_at(ico, entry + 8)];
            assert!(image.starts_with(b"\x89PNG\r\n\x1a\n"));
            let decoded = eframe::icon_data::from_png_bytes(image).unwrap();
            assert_eq!((decoded.width as usize, decoded.height as usize), (width, height));
            sizes.push(width);
        }
        for expected in [16, 24, 32, 48, 64, 256] {
            assert!(sizes.contains(&expected), "missing nightly icon size {expected}");
        }
    }

    const ICO: &[u8] = include_bytes!("../../../assets/app-icon/photocraft.ico");
    const WXS: &str = include_str!("../../../packaging/windows/photocraft.wxs");

    fn u16_at(b: &[u8], i: usize) -> usize {
        u16::from_le_bytes([b[i], b[i + 1]]) as usize
    }
    fn u32_at(b: &[u8], i: usize) -> usize {
        u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
    }

    #[test]
    fn window_icon_decodes() {
        let icon = window_icon();
        assert!(icon.width >= 256 && icon.width == icon.height, "{}x{}", icon.width, icon.height);
        assert_eq!(icon.rgba.len(), icon.width as usize * icon.height as usize * 4);
        assert!(icon.rgba.chunks(4).any(|p| p[3] > 0), "the icon isn't blank");
    }

    /// The `.ico` build.rs embeds: every size Windows asks for, each a valid PNG or BMP image.
    #[test]
    fn exe_icon_has_every_shell_size() {
        assert_eq!((u16_at(ICO, 0), u16_at(ICO, 2)), (0, 1), "ICONDIR header, type 1 (icon)");
        let n = u16_at(ICO, 4);
        let mut sizes = Vec::new();
        for i in 0..n {
            let e = 6 + i * 16;
            let w = if ICO[e] == 0 { 256 } else { ICO[e] as usize };
            let h = if ICO[e + 1] == 0 { 256 } else { ICO[e + 1] as usize };
            assert_eq!(w, h);
            let (len, off) = (u32_at(ICO, e + 8), u32_at(ICO, e + 12));
            let data = ICO.get(off..off + len).expect("image data inside the file");
            let png = data.starts_with(b"\x89PNG\r\n\x1a\n");
            let bmp = data.len() >= 40 && u32_at(data, 0) == 40;
            assert!(png || bmp, "{w}px entry is neither PNG nor BMP");
            if png {
                // IHDR width/height match the directory entry.
                let pw = u32::from_be_bytes([data[16], data[17], data[18], data[19]]) as usize;
                assert_eq!(pw, w, "{w}px entry holds a {pw}px PNG");
            }
            sizes.push(w);
        }
        for want in [16, 24, 32, 48, 64, 256] {
            assert!(sizes.contains(&want), "photocraft.ico lacks {want}px (has {sizes:?})");
        }
    }

    /// The value of `attr="…"` inside `element`.
    fn attr<'a>(element: &'a str, attr: &str) -> Option<&'a str> {
        let key = format!(" {attr}=\"");
        let start = element.find(&key)? + key.len();
        element[start..].split('"').next()
    }

    /// Each `<tag …>` element's text up to its closing `>`.
    fn elements<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
        let open = format!("<{tag} ");
        xml.match_indices(&open).map(|(i, _)| &xml[i..i + xml[i..].find('>').unwrap()]).collect()
    }

    /// ICE50 (#248): advertised shortcut icons are cached under their `<Icon Id>`; without the
    /// target's extension the shell shows a blank page on the Start Menu and the taskbar.
    #[test]
    fn msi_shortcut_icons_keep_the_exe_extension() {
        let icons: Vec<&str> = elements(WXS, "Icon").iter().filter_map(|e| attr(e, "Id")).collect();
        assert!(!icons.is_empty());
        for id in &icons {
            assert!(id.ends_with(".exe") || id.ends_with(".ico"), "<Icon Id=\"{id}\"> needs an .exe or .ico extension");
        }
        let shortcuts = elements(WXS, "Shortcut");
        assert!(!shortcuts.is_empty());
        for s in shortcuts {
            let icon = attr(s, "Icon").expect("shortcuts name their icon");
            assert!(icons.contains(&icon), "shortcut icon {icon} isn't an <Icon>");
            if attr(s, "Advertise") == Some("yes") {
                // Every shortcut in the MSI targets photocraft.exe.
                assert!(icon.ends_with(".exe"), "advertised shortcut icon {icon} must end in .exe like its target (ICE50)");
            }
        }
        let arp = WXS.split("Id=\"ARPPRODUCTICON\" Value=\"").nth(1).and_then(|r| r.split('"').next()).expect("ARPPRODUCTICON");
        assert!(icons.contains(&arp), "ARPPRODUCTICON {arp} isn't an <Icon>");
        // The Start Menu shortcut must not set its own AppUserModelID: the process keeps the
        // implicit one, and a mismatch would split the taskbar button from the shortcut.
        assert!(!WXS.contains("System.AppUserModel.ID"));
    }
}
