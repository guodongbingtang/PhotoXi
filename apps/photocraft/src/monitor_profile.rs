//! Windows display ICC profiles for the colour-managed canvas.

use std::sync::mpsc::Receiver;

use photocraft_engine::display_color::Display;

pub type Detection = Result<Vec<Display>, String>;

/// Read Windows' display profiles on a worker thread.
pub fn detect_async() -> Option<Receiver<Detection>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("display-profiles".into())
        .spawn(move || {
            let _ = tx.send(detect());
        })
        .ok()?;
    Some(rx)
}

fn detect() -> Detection {
    let displays: Vec<Display> = craft_win32::display::displays().into_iter().enumerate().map(|(i, d)| windows_display(i, d)).collect();
    if displays.is_empty() { Err("Windows reported no display attached to the desktop".into()) } else { Ok(displays) }
}

/// `d` as the engine's display: its number from the device name (`DISPLAY2` is 2, else its
/// place in the list), and its profile's bytes and file name when the file is an ICC profile.
fn windows_display(index: usize, d: craft_win32::display::Display) -> Display {
    if let Some(e) = &d.profile_error {
        log::warn!("couldn't read the colour profile of {}: {e}", d.device);
    }
    let id = device_number(&d.device).unwrap_or_else(|| u32::try_from(index + 1).unwrap_or(u32::MAX));
    let icc = d.profile.as_deref().and_then(read_icc_file);
    if let (Some(path), None) = (&d.profile, &icc) {
        log::warn!("the colour profile of {} isn't a readable ICC file: {}", d.device, path.display());
    }
    let file_name = d.profile.as_deref().and_then(std::path::Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let profile_name = file_name.filter(|_| icc.is_some());
    let name = if d.name.trim().is_empty() { format!("Display {id}") } else { d.name.trim().to_owned() };
    Display { id, name, frame: d.frame.map(f64::from), profile_name, icc: icc.map(std::sync::Arc::new) }
}

/// The number a display device name ends with, such as 2 for `DISPLAY2`; `None` without one.
fn device_number(device: &str) -> Option<u32> {
    let digits = device.len() - device.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    device[device.len() - digits..].parse().ok().filter(|&n| n != 0)
}

/// The ICC profile at `path`: at most 64 MiB, with the `acsp` signature at offset 36.
fn read_icc_file(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    const MAX_ICC_BYTES: u64 = 64 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_ICC_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_ICC_BYTES && bytes.len() >= 132 && bytes.get(36..40) == Some(b"acsp")).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_number_comes_from_the_end_of_its_device_name() {
        assert_eq!(device_number("DISPLAY12"), Some(12));
        assert_eq!(device_number("DISPLAY"), None);
        assert_eq!(device_number("DISPLAY0"), None, "0 is not a display number");
        assert_eq!(device_number(""), None);
    }

    #[test]
    fn only_an_icc_file_within_the_limit_is_read_as_a_profile() {
        let dir = std::env::temp_dir().join(format!("pc-monitor-icc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut profile = vec![0u8; 200];
        profile[36..40].copy_from_slice(b"acsp");
        let good = dir.join("good.icc");
        std::fs::write(&good, &profile).unwrap();
        let junk = dir.join("junk.icc");
        std::fs::write(&junk, vec![b'x'; 200]).unwrap();
        let huge = dir.join("huge.icc");
        {
            // A valid signature, so only the size can reject it.
            use std::io::{Seek as _, SeekFrom, Write as _};
            let mut file = std::fs::File::create(&huge).unwrap();
            file.set_len(64 * 1024 * 1024 + 1).unwrap();
            file.seek(SeekFrom::Start(36)).unwrap();
            file.write_all(b"acsp").unwrap();
        }
        assert_eq!(read_icc_file(&good), Some(profile));
        assert!(read_icc_file(&junk).is_none() && read_icc_file(&huge).is_none() && read_icc_file(&dir.join("missing.icc")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
