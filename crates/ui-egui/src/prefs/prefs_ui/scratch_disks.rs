use std::path::{Component, Path, Prefix};
use std::sync::{Arc, OnceLock};

use craft::behavior::{ColumnWidth, IconId};
use craft::i18n::Word;
use craft::theme::variant::Tone;
use craft::ui::buttons::IconButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::display::Text;
use craft::ui::layout::{CellAlign, empty_cell};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::style::TypeRole;
use photocraft_engine::prefs::ScratchDisk;
use serde_json::{Value, json};

struct Drive {
    letter: u8,
    free_bytes: Option<u64>,
}

#[derive(Clone)]
struct DriveScan(Arc<OnceLock<Vec<Drive>>>);

fn scan_id() -> egui::Id {
    egui::Id::unique("prefs-scratch-drive-scan")
}

pub(super) fn reset_scan(ctx: &egui::Context) {
    ctx.data_mut(|data| {
        let id = scan_id();
        if data.get_temp::<DriveScan>(id).is_some_and(|scan| scan.0.get().is_some()) {
            data.remove::<DriveScan>(id);
        }
    });
}

fn drive_letter(path: &Path) -> Option<u8> {
    match path.components().next()? {
        Component::Prefix(prefix) if path.has_root() => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

fn windows_drives() -> Vec<Drive> {
    let mut drives = Vec::new();
    for root in winsafe::GetLogicalDriveStrings().unwrap_or_default() {
        if winsafe::GetDriveType(Some(&root)) != winsafe::co::DRIVE::FIXED {
            continue;
        }
        let Some(letter) = drive_letter(Path::new(&root)) else { continue };
        let mut bytes = 0;
        let free_bytes = winsafe::GetDiskFreeSpaceEx(Some(&root), Some(&mut bytes), None, None).ok().map(|()| bytes);
        drives.push(Drive { letter, free_bytes });
    }
    drives.sort_by_key(|drive| drive.letter);
    drives
}

/// A snapshot per dialog. If a drive is slow, reuse the in-flight scan when reopening the page.
fn scan(ui: &egui::Ui) -> Option<DriveScan> {
    let id = scan_id();
    let ctx = ui.ctx();
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ctx) {
        return ctx.data(|data| data.get_temp::<DriveScan>(id));
    }
    let viewport = ctx.viewport_id();
    ctx.data_mut(|data| {
        if let Some(scan) = data.get_temp::<DriveScan>(id) {
            return Some(scan);
        }
        let scan = DriveScan(Arc::new(OnceLock::new()));
        let result = Arc::clone(&scan.0);
        let ctx = ctx.clone();
        if std::thread::Builder::new()
            .name("pc-scratch-drives".into())
            .spawn(move || {
                let _ = result.set(windows_drives());
                ctx.request_repaint_of(viewport);
            })
            .is_err()
        {
            let _ = scan.0.set(Vec::new());
        }
        data.insert_temp(id, scan.clone());
        Some(scan)
    })
}

fn drive_folder(letter: u8) -> String {
    format!("{}:\\PhotoXi Scratch", char::from(letter))
}

fn candidates(mut disks: Vec<ScratchDisk>, drives: &[Drive], temp: &Path) -> Vec<ScratchDisk> {
    disks.retain(|disk| disk.resolved_path(temp).is_some());
    let temp_drive = drive_letter(temp);
    for drive in drives {
        if !disks.iter().filter_map(|disk| disk.resolved_path(temp).and_then(drive_letter)).any(|letter| letter == drive.letter) {
            let path = if temp_drive == Some(drive.letter) { ScratchDisk::SYSTEM_TEMP.into() } else { drive_folder(drive.letter) };
            disks.push(ScratchDisk { path, enabled: false });
        }
    }
    disks
}

/// Stage edits in the Preferences draft. The existing Apply/OK path sends them through prefs.set.
pub(super) fn rows(ui: &mut egui::Ui, stored: &Value) -> Option<Value> {
    let selected: Vec<ScratchDisk> = serde_json::from_value(stored.clone()).ok()?;
    let scan = scan(ui);
    let drives = scan.as_ref().and_then(|scan| scan.0.get());
    let temp = std::env::temp_dir();
    let stats = photocraft_raster::spill::stats();
    let mut disks = candidates(selected, drives.map_or(&[], Vec::as_slice), &temp);
    let mut changed = false;
    Stack::new().gap(Gap::Stack).show(ui, |ui, _| {
        Text::new(Word::keyed("setting.scratchDisks.disks", "Disks")).role(TypeRole::BodyStrong).show(ui);
        changed |= disk_table(ui, &mut disks, drives.map_or(&[], Vec::as_slice), &temp, &stats);
        if drives.is_none() {
            Text::new(tl!("Reading scratch drives…")).show(ui);
        } else if disks.is_empty() {
            Text::new(tl!("No local scratch drives found.")).show(ui);
        }
        Text::new(tl!("Checked drives are used in order. If a drive is full or unavailable, spilling tries the next drive.")).role(TypeRole::Caption).show(ui);
        if stats.free_space_unmeasured {
            let dir = stats.dir.as_deref().map(|p| p.display().to_string()).unwrap_or_else(|| tl!("Unknown").into());
            let template = tl!("The current scratch directory ({path}) doesn't report its free space, so PhotoCraft can't stop before it fills up, and large files get no extra room from it without a Scratch Size Limit. This warning applies to the current configuration; changes above take effect on Apply or OK. Set a limit or use a local disk.").replace("PhotoCraft", "PhotoXi");
            let warning = crate::i18n::fmt(&template, &[("path", &dir)]);
            Text::new(warning).tone(Tone::Warn).show(ui);
        }
    });
    changed.then(|| json!(disks))
}

fn disk_table(ui: &mut egui::Ui, disks: &mut [ScratchDisk], drives: &[Drive], temp: &Path, stats: &photocraft_raster::spill::SpillStats) -> bool {
    let count = disks.len();
    let mut changed = false;
    let mut reorder = None;
    const COLUMNS: [ColumnWidth; 5] = [ColumnWidth::Content; 5];
    Grid::new(&COLUMNS).id_salt("scratch-drive-table").gap(Gap::Stack).cells(CellAlign::Center).show(ui, |ui, _| {
        for header in [tl!("Order"), tl!("Drive"), tl!("Free Space"), tl!("Info")] {
            Text::new(header).role(TypeRole::Caption).show(ui);
        }
        empty_cell(ui);
        for (index, disk) in disks.iter_mut().enumerate() {
            let Some(path) = disk.resolved_path(temp) else { continue };
            let letter = drive_letter(path);
            let is_temp = disk.path.trim() == ScratchDisk::SYSTEM_TEMP;
            let label = match letter {
                Some(letter) if is_temp || disk.path.eq_ignore_ascii_case(&drive_folder(letter)) => format!("{}:\\", char::from(letter)),
                _ if is_temp => tl!("System temporary folder").to_owned(),
                _ => disk.path.clone(),
            };
            let details = path.display().to_string();
            let status = if stats.dir.as_deref() == Some(path) {
                if stats.paused { tl!("Scratch Disk Paused") } else { tl!("In Use") }
            } else if is_temp {
                tl!("System temporary folder")
            } else {
                ""
            };
            Text::new((index + 1).to_string()).show(ui);
            let before = disk.enabled;
            Checkbox::new(Bind::bound(&mut disk.enabled)).label(label).tooltip(details).id_salt(("drive-enabled", index)).show(ui);
            changed |= disk.enabled != before;
            let free = drives.iter().find(|drive| Some(drive.letter) == letter).and_then(|drive| drive.free_bytes);
            let space = free.map_or_else(|| "—".into(), |bytes| format!("{:.2} GiB", bytes as f64 / (1u64 << 30) as f64));
            Text::new(space).show(ui);
            if status.is_empty() {
                empty_cell(ui);
            } else {
                Text::new(status).show(ui);
            }
            Row::new().id_salt(("drive-order", index)).show(ui, |ui, _| {
                for (other, icon, tip) in
                    [(index.checked_sub(1), "chevron_up", tl!("Move Up")), ((index + 1 < count).then_some(index + 1), "chevron_down", tl!("Move Down"))]
                {
                    let button = IconButton::new(IconId::new(icon)).label(tip).tooltip(tip).enabled(other.is_some()).show(ui);
                    if clicked(&button)
                        && let Some(other) = other
                    {
                        reorder = Some((index, other));
                    }
                }
            });
        }
    });
    if let Some((from, to)) = reorder {
        disks.swap(from, to);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_custom_folders_and_the_system_temp_drive_keep_their_priority() {
        let drives = [Drive { letter: b'C', free_bytes: None }, Drive { letter: b'D', free_bytes: None }, Drive { letter: b'E', free_bytes: None }];
        let disks = vec![
            ScratchDisk { path: r"d:\Working Scratch".into(), enabled: true },
            ScratchDisk { path: ScratchDisk::SYSTEM_TEMP.into(), enabled: true },
            ScratchDisk::default(),
        ];
        let rows = candidates(disks, &drives, Path::new(r"C:\UserTemp"));
        let values: Vec<_> = rows.iter().map(|disk| (disk.path.as_str(), disk.enabled)).collect();
        assert_eq!(values, [(r"d:\Working Scratch", true), (ScratchDisk::SYSTEM_TEMP, true), (r"E:\PhotoXi Scratch", false)]);
    }

    #[test]
    fn drive_checkboxes_and_reorder_buttons_share_the_table() {
        use egui_kittest::kittest::Queryable;

        let mut harness = egui_kittest::Harness::builder().build_ui_state(
            |ui, disks: &mut Vec<ScratchDisk>| {
                disk_table(ui, disks, &[], Path::new(r"C:\Temp"), &Default::default());
            },
            vec![ScratchDisk { path: drive_folder(b'D'), enabled: false }, ScratchDisk { path: drive_folder(b'E'), enabled: false }],
        );
        harness.run_steps(3);
        harness.get_by_role_and_label(egui::accesskit::Role::CheckBox, "D:\\").click();
        harness.run_steps(2);
        let [first, second] = harness.state().as_slice() else { panic!("two scratch drives") };
        assert!(first.enabled && !second.enabled);

        let down = harness
            .get_all_by_role_and_label(egui::accesskit::Role::Button, "Move Down")
            .find(|button| !button.accesskit_node().is_disabled())
            .expect("the first drive can move down");
        down.click();
        harness.run_steps(3);
        assert_eq!(
            harness.state().as_slice(),
            &[ScratchDisk { path: drive_folder(b'E'), enabled: false }, ScratchDisk { path: drive_folder(b'D'), enabled: true }]
        );
    }
}
