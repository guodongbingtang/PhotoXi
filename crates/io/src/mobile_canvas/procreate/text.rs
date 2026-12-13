//! The text metadata and the saved paint texture are separate archive objects.

use std::io::Read;

use photocraft_doc::{
    Color, TextLayer,
    text::{CharStyle, Orientation, ParagraphRun, ParagraphStyle, TextAlign, TextRun, TextShape},
};
use photocraft_geom::Affine;
use plist::{Dictionary, Value};

use super::{Archive, Composite};

const MAX_TEXT_BYTES: usize = 128 << 10;
const MAX_TEXT_RUNS: usize = 4096;
const MAX_PDF_STREAM: usize = 512 << 10;

impl<'a> Archive<'a> {
    fn value(&self, value: &'a Value) -> Option<&'a Value> {
        if value.as_uid().is_some() { self.resolve(value) } else { Some(value) }
    }

    fn string(&self, value: &'a Value) -> Option<&'a str> {
        let value = self.value(value)?;
        value.as_string().or_else(|| self.value(value.as_dictionary()?.get("NS.string")?)?.as_string())
    }

    fn property(&self, dict: &'a Dictionary, key: &str) -> Option<&'a Value> {
        if let Some(keys) = dict.get("NS.keys") {
            let keys = self.value(keys)?.as_array()?;
            let values = self.value(dict.get("NS.objects")?)?.as_array()?;
            if keys.len() != values.len() || keys.len() > 128 {
                return None;
            }
            return keys.iter().zip(values).find_map(|(k, v)| (self.string(k)? == key).then(|| self.value(v)).flatten());
        }
        self.value(dict.get(key)?)
    }
}

fn number(value: &Value) -> Option<f32> {
    let n = value.as_real().or_else(|| value.as_signed_integer().map(|v| v as f64))? as f32;
    (n.is_finite() && n.abs() <= 1_000_000.0).then_some(n)
}

fn leb128(bytes: &mut &[u8]) -> Option<usize> {
    let mut out = 0u32;
    for shift in (0..=21).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        out |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return usize::try_from(out).ok();
        }
    }
    None
}

fn styles(archive: &Archive<'_>, attrs: &Dictionary, to_pt: f32) -> (CharStyle, ParagraphStyle, bool) {
    let attr = |key| archive.property(attrs, key);
    let numeric = |key, default| attr(key).and_then(number).unwrap_or(default);
    let on = |key| attr(key).is_some_and(|value| value.as_boolean().unwrap_or_else(|| number(value).is_some_and(|n| n != 0.0)));
    let font = attr("_CFN").and_then(|v| archive.string(v)).filter(|s| s.len() <= 1024).unwrap_or_default();
    let size = numeric("_CFZ", 12.0).clamp(0.01, 100_000.0);
    let color = attr("NSColor").and_then(Value::as_dictionary);
    let component = |key, default| color.and_then(|c| archive.property(c, key)).and_then(number).unwrap_or(default).clamp(0.0, 1.0);
    let paragraph = attr("NSParagraphStyle").and_then(Value::as_dictionary);
    let setting = |key| paragraph.and_then(|p| archive.property(p, key)).and_then(number).unwrap_or(0.0);
    let line_spacing = setting("NSLineSpacing");
    let min_height = setting("NSMinimumLineHeight");
    let max_height = setting("NSMaximumLineHeight");
    let leading = if min_height > 0.0 && min_height == max_height {
        Some(min_height * to_pt)
    } else {
        (line_spacing != 0.0).then_some((size * 1.2 + line_spacing).max(0.01) * to_pt)
    };
    let char_style = CharStyle {
        font_family: font.to_owned(),
        postscript_name: (!font.is_empty()).then(|| font.to_owned()),
        size_pt: size * to_pt,
        color: Color::rgba(component("UIRed", 0.0), component("UIGreen", 0.0), component("UIBlue", 0.0), component("UIAlpha", 1.0)),
        tracking: (numeric("_CFT", 0.0) * 1000.0 / size).clamp(-10_000.0, 10_000.0),
        kern: (numeric("_CFK", 0.0) * 1000.0 / size).clamp(-10_000.0, 10_000.0),
        leading_pt: leading,
        baseline_shift_pt: numeric("NSBaselineOffset", 0.0) * to_pt,
        faux_italic: on("NSObliqueness"),
        underline: on("NSUnderline"),
        strikethrough: on("NSStrikethrough"),
        ..Default::default()
    };
    let paragraph_style = ParagraphStyle {
        align: match setting("NSAlignment") as i32 {
            1 => TextAlign::Right,
            2 => TextAlign::Center,
            3 => TextAlign::JustifyLeft,
            _ => TextAlign::Left,
        },
        first_line_indent_pt: setting("NSFirstLineHeadIndent") * to_pt,
        start_indent_pt: setting("NSHeadIndent") * to_pt,
        end_indent_pt: -setting("NSTailIndent") * to_pt,
        space_before_pt: setting("NSParagraphSpacingBefore") * to_pt,
        space_after_pt: setting("NSParagraphSpacing") * to_pt,
        ..Default::default()
    };
    (char_style, paragraph_style, on("CTVerticalForms"))
}

fn runs(archive: &Archive<'_>, attributed: &Dictionary, text: &str, to_pt: f32) -> Option<(Vec<TextRun>, Vec<ParagraphRun>, Orientation)> {
    let attrs = archive.value(attributed.get("NSAttributes")?)?;
    let style_array = attrs.as_array().map(Vec::as_slice).or_else(|| {
        let dict = attrs.as_dictionary()?;
        if dict.contains_key("NS.keys") {
            return None;
        }
        archive.value(dict.get("NS.objects")?)?.as_array().map(Vec::as_slice)
    });
    let mut settings = Vec::new();
    if let Some(items) = style_array {
        if items.len() > MAX_TEXT_RUNS {
            return None;
        }
        for item in items {
            settings.push(styles(archive, archive.value(item)?.as_dictionary()?, to_pt));
        }
    } else {
        settings.push(styles(archive, attrs.as_dictionary()?, to_pt));
    }
    let orientation = if settings.first()?.2 { Orientation::Vertical } else { Orientation::Horizontal };
    let mut characters = Vec::new();
    let mut paragraphs = Vec::new();
    if let Some(value) = attributed.get("NSAttributeInfo").and_then(|v| archive.value(v)).filter(|v| v.as_string() != Some("$null")) {
        let mut data = if let Some(dict) = value.as_dictionary() { archive.value(dict.get("NS.data")?)?.as_data()? } else { value.as_data()? };
        let mut chars = text.chars();
        while !data.is_empty() {
            let mut units = leb128(&mut data)?;
            let style = settings.get(leb128(&mut data)?)?;
            if units == 0 || characters.len() >= MAX_TEXT_RUNS {
                return None;
            }
            let prior_len = chars.as_str().len();
            while units != 0 {
                units = units.checked_sub(chars.next()?.len_utf16())?;
            }
            let len = prior_len - chars.as_str().len();
            characters.push(TextRun { len, style: style.0.clone() });
            paragraphs.push(ParagraphRun { len, style: style.1.clone() });
        }
        if !chars.as_str().is_empty() {
            return None;
        }
    }
    if characters.is_empty() {
        let (style, paragraph, _) = settings.into_iter().next()?;
        characters.push(TextRun { len: text.len(), style });
        paragraphs.push(ParagraphRun { len: text.len(), style: paragraph });
    }
    Some((characters, paragraphs, orientation))
}

/// Native print previews can provide a more accurate first baseline than the font size.
/// Read only bounded streams and numeric text matrices. The PDF is never rendered.
fn first_baseline(mut pdf: &[u8]) -> Option<f64> {
    if pdf.len() > MAX_PDF_STREAM {
        return None;
    }
    let mut baseline = None::<f64>;
    let mut remaining = MAX_PDF_STREAM;
    for _ in 0..32 {
        let Some(start) = pdf.windows(7).position(|w| w == b"stream\n" || w == b"stream\r") else { break };
        let tail = pdf.get(start + 7..)?;
        let tail = if pdf.get(start + 6) == Some(&b'\r') { tail.strip_prefix(b"\n").unwrap_or(tail) } else { tail };
        let end = tail.windows(9).position(|w| w == b"endstream")?;
        let (stream, rest) = tail.split_at_checked(end)?;
        pdf = rest.get(9..)?;
        let mut inflated = Vec::new();
        let content = if stream.first() == Some(&0x78) {
            let mut decoder = flate2::read::ZlibDecoder::new(stream).take(remaining as u64 + 1);
            if decoder.read_to_end(&mut inflated).is_err() {
                continue;
            }
            inflated.as_slice()
        } else {
            stream
        };
        remaining = remaining.checked_sub(content.len())?;
        let mut pending = [0.0f64; 6];
        let mut count = 0usize;
        let mut in_text = false;
        for token in content.split(u8::is_ascii_whitespace).filter(|t| !t.is_empty()) {
            if token == b"Tm" && in_text && count == 6 {
                let y = -pending[5];
                if (0.0..=1_000_000.0).contains(&y) {
                    baseline = Some(baseline.map_or(y, |current| current.min(y)));
                }
            }
            match token {
                b"BT" => in_text = true,
                b"ET" => in_text = false,
                _ => {}
            }
            if count < pending.len()
                && token.len() <= 48
                && let Some(value) = std::str::from_utf8(token).ok().and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite())
            {
                if let Some(slot) = pending.get_mut(count) {
                    *slot = value;
                }
                count += 1;
            } else {
                count = 0;
            }
        }
    }
    baseline
}

pub(super) fn read(archive: &Archive<'_>, meta: &Composite<'_>, reference: &Value, layer: &Dictionary) -> Option<TextLayer> {
    let text = archive.dictionary(reference)?;
    let attributed = archive.dictionary(text.get("attributedString")?)?;
    let string = archive.string(attributed.get("NSString")?)?;
    if string.len() > MAX_TEXT_BYTES {
        return None;
    }
    let to_pt = 72.0 / meta.dpi.unwrap_or(72.0);
    if !to_pt.is_finite() || !(0.0001..=100.0).contains(&to_pt) {
        return None;
    }
    let (runs, paragraphs, orientation) = runs(archive, attributed, string, to_pt)?;
    let json = archive.string(text.get("transform")?)?;
    if json.len() > 1024 {
        return None;
    }
    let [a, b, c, d, x, y] = serde_json::from_str::<[f64; 6]>(json).ok()?;
    if ![a, b, c, d, x, y].iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.0) {
        return None;
    }
    let (w, h) = (f64::from(meta.width), f64::from(meta.height));
    let mut transform = Affine { m: [a, -b, -c, d, x, h - y] };
    for code in meta.orientations {
        let m = match code {
            2 => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
            3 => [-1.0, 0.0, 0.0, -1.0, w, h],
            4 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
            6 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
            8 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
            _ => continue,
        };
        transform = transform.then(&Affine { m });
    }
    transform.inverse()?;
    let font_px = f64::from(runs.first()?.style.size_pt / to_pt);
    let baseline = layer.get("textPDF").and_then(|pdf| archive.value(pdf)).and_then(Value::as_data).and_then(first_baseline).unwrap_or(font_px);
    let width = text.get("width").and_then(number).filter(|w| *w > 0.0);
    let shape = width.map_or(TextShape::Point, |width| {
        // The archive supplies a wrap width but has no fixed clipping height.
        let height = (font_px * 4.0 * (string.chars().count().max(1) as f64)).clamp(1.0, 1_000_000.0) as f32;
        let top = (baseline - font_px) as f32;
        TextShape::Box { x: 0.0, y: top, width, height }
    });
    if matches!(shape, TextShape::Point) {
        transform = transform.mul(&Affine::translate(0.0, baseline));
    }
    let mut layer = TextLayer { text: string.to_owned(), transform, runs, paragraphs, shape, orientation, ..Default::default() };
    layer.sync_summary();
    Some(layer)
}
