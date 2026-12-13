//! Applying the drive order configures real tile storage, including a fallback.

use std::time::{Duration, Instant};

use photocraft_color::PixelFormat;
use photocraft_engine::Session;
use photocraft_geom::Rect;
use photocraft_raster::{Surface, spill};
use serde_json::json;

#[test]
fn the_first_usable_checked_disk_is_used_for_tile_storage() {
    let _process = crate::lock(&crate::PROCESS);
    let temp = tempfile::tempdir().unwrap();
    let unusable = temp.path().join("not-a-directory");
    std::fs::write(&unusable, b"already a file").unwrap();
    let fallback = temp.path().join("fallback");
    let disabled = temp.path().join("unchecked");
    let mut session = Session::new();
    let drives = json!([
        {"path": &disabled, "enabled": false},
        {"path": &unusable, "enabled": true},
        {"path": &fallback, "enabled": true},
    ]);
    session.execute("prefs.set", json!({"path": "scratchDisks.disks", "value": drives})).unwrap();
    spill::retry_now_for_tests();
    let start = Instant::now();
    loop {
        spill::maintain_budget();
        let stats = spill::stats();
        if stats.dir.as_deref() == Some(fallback.as_path()) && spill::enabled() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{stats:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!disabled.exists());
    assert_eq!(std::fs::read(&unusable).unwrap(), b"already a file");

    // An unrelated Apply leaves the working fallback in use.
    session.execute("prefs.set", json!({"path": "performance.historyStates", "value": 12})).unwrap();
    assert_eq!(spill::stats().dir.as_deref(), Some(fallback.as_path()));
    let mut pixels = Surface::new(PixelFormat::RGBA8);
    pixels.fill_rect(Rect::from_xywh(0, 0, 16, 16), &[1.0, 0.0, 0.0, 1.0]);
    spill::set_budget(1);
    spill::settle();
    assert!(spill::stats().scratch_bytes > 0, "the checked drive receives actual scratch data");

    // Changing the order reconfigures scratch without discarding the previous disk's tiles.
    let preferred = temp.path().join("first");
    let drives = json!([{"path": &preferred, "enabled": true}, {"path": &fallback, "enabled": true}]);
    session.execute("prefs.set", json!({"path": "scratchDisks.disks", "value": drives})).unwrap();
    assert_eq!(spill::stats().dir.as_deref(), Some(preferred.as_path()));

    // Unchecking every drive stops new spills. Existing tiles stay readable.
    session.execute("prefs.set", json!({"path": "scratchDisks.disks", "value": []})).unwrap();
    assert!(!spill::enabled());
    assert_eq!(pixels.pixel(0, 0), vec![1.0, 0.0, 0.0, 1.0]);
}
