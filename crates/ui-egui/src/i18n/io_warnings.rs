use super::{Lang, fmt, tr};

/// Importers and the command API keep their original diagnostics. Localize the
/// messages shown in the desktop UI, preserving any font or document names.
pub(crate) fn io_warning(lang: Lang, warning: &str) -> String {
    if let Some(font) = warning.strip_prefix("font '").and_then(|rest| rest.strip_suffix("' is not installed; text may render using a fallback face")) {
        return fmt(tr(lang, "Font “{font}” is not installed"), &[("font", font)]);
    }
    // Some diagnostics append the names of the affected layers.
    let (message, names) = warning.split_once(" (\"").map_or((warning, None), |(message, names)| (message, Some(names)));
    let line = diagnostic(lang, message);
    if line == message {
        return warning.into();
    }
    match names {
        Some(names) => format!("{line} (\"{names}"),
        None => line,
    }
}

/// Localize a rendered diagnostic while keeping the original text available to the caller.
pub(crate) fn diagnostic(lang: Lang, message: &str) -> String {
    let localized = tr(lang, message);
    if localized != message {
        return localized.to_owned();
    }
    for (prefix, suffix, key, param) in [
        ("effect noise on `", "` uses the CPU path", "effect noise on `{name}` uses the CPU path", "name"),
        ("effect blur on `", "` too wide for the GPU path", "effect blur on `{name}` too wide for the GPU path", "name"),
        ("effects of `", "` reach too far to build per page", "effects of `{name}` reach too far to build per page", "name"),
        ("Advanced Blending on `", "` (composited on the CPU)", "Advanced Blending on `{name}` (composited on the CPU)", "name"),
        ("Stroke Emboss on `", "` (composited on the CPU)", "Stroke Emboss on `{name}` (composited on the CPU)", "name"),
        ("pattern `", "` larger than the GPU texture limit", "pattern `{name}` larger than the GPU texture limit", "name"),
        ("pattern `", "` too large for a GPU texture; the CPU path paints it", "pattern `{name}` too large for a GPU texture; the CPU path paints it", "name"),
        ("Procreate blend mode ", " opens as Normal", "Procreate blend mode {id} opens as Normal", "id"),
        ("ibisPaint blend mode ", " opens using the default blend mode", "ibisPaint blend mode {id} opens using the default blend mode", "id"),
        (
            "",
            ": opened the full-resolution composite as one editable layer; source layers were not imported",
            "{format}: opened the full-resolution composite as one editable layer; source layers were not imported",
            "format",
        ),
        ("", " layer(s) flattened; layers, masks and blend modes are not kept", "{n} layer(s) flattened; layers, masks and blend modes are not kept", "n"),
        (
            "Could not complete your request because the layer \"",
            "\" is locked",
            "Could not complete your request because the layer \"{name}\" is locked",
            "name",
        ),
        ("unknown file format: ", "", "unknown file format: {name}", "name"),
        ("not enough memory: ", "", "not enough memory: {detail}", "detail"),
        ("no such layer ", "", "no such layer {layer}", "layer"),
    ] {
        if let Some(value) = message.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(suffix)) {
            let translated = tr(lang, key);
            return if translated == key { message.into() } else { fmt(translated, &[(param, value)]) };
        }
    }
    if let Some((format @ ("ibisPaint" | "Procreate"), reason)) = message.split_once(": ") {
        let translated = tr(lang, reason);
        if translated != reason {
            return format!("{format}：{translated}");
        }
    }
    message.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_import_warnings_keep_names_and_follow_the_ui_language() {
        let procreate = "Procreate: layer compositing can differ from the original; editing history and time-lapse video are not imported";
        let font = "font 'HelloParisSerifVariable-Reg_Medium' is not installed; text may render using a fallback face";
        let blend = "Procreate blend mode 18 opens as Normal (\"Original label\")";
        assert_eq!(io_warning(Lang::EN, font), "Font “HelloParisSerifVariable-Reg_Medium” is not installed");
        assert_eq!(io_warning(Lang::EN, procreate), procreate);
        assert_eq!(io_warning(Lang::EN, blend), blend);
        let Some(zh) = Lang::from_code("zh-hans") else { return };
        assert_eq!(io_warning(zh, procreate), "Procreate：图层混合效果可能与原图不同。编辑历史和延时录像未导入。");
        assert_eq!(io_warning(zh, font), "未安装字体“HelloParisSerifVariable-Reg_Medium”");
        let quoted_font = "font 'Sample (\"Bold\")' is not installed; text may render using a fallback face";
        assert_eq!(io_warning(zh, quoted_font), r#"未安装字体“Sample ("Bold")”"#);
        assert_eq!(io_warning(zh, blend), "Procreate 混合模式 18 已按正常模式打开 (\"Original label\")");
        assert_eq!(io_warning(zh, "ibisPaint: unrecognized saved layer table"), "ibisPaint：无法识别已保存的图层列表");
        assert_eq!(diagnostic(zh, "Could not complete your request because the layer \"custom name\" is locked"), "图层“custom name”已锁定，无法完成此操作。");
        assert_eq!(io_warning(zh, "third-party note"), "third-party note");
    }

    #[test]
    fn chinese_document_dimensions_repeat_the_unit() {
        let Some(zh) = Lang::from_code("zh-hans") else { return };
        let template = tr(zh, "{w} {unit} x {h} {unit} ({ppi} ppi)");
        assert_eq!(fmt(template, &[("w", "10"), ("h", "5"), ("unit", "厘米"), ("ppi", "300")]), "10 厘米 × 5 厘米（300 ppi）");
    }
}
