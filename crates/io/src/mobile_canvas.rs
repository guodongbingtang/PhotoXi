//! Import layered ibisPaint and Procreate projects and their saved composites.

mod ipv;
mod procreate;

pub(crate) use ipv::{import_ipv, is_ipv};
pub(crate) use procreate::import_procreate;

use crate::{ImportResult, IoError};
use photocraft_doc::{TextLayer, text::TextAlign};
use photocraft_geom::{Point, Rect};

pub(crate) const EXTENSIONS: &[&str] = &["ipv", "procreate"];

fn invalid(format: &str, reason: &str) -> IoError {
    IoError::Read(format!("{format}: {reason}"))
}

/// Register the editable layout to the source ink before a font substitution or a
/// different font's ascent can move it. Retain the saved pixels for an unmodified edit session.
fn register_text_pixels(text: &mut TextLayer, dpi: f32) {
    let Some(pixels) = &text.cache else { return };
    let saved = pixels.content_bounds();
    if saved.width() > 2 && saved.height() > 2 {
        let layout = photocraft_text::shared().lock().unwrap_or_else(std::sync::PoisonError::into_inner).layout(text, dpi);
        let ink = photocraft_text::render::ink_rect(&layout, &text.transform).inflate(-1);
        if !ink.is_empty() {
            let align = text.paragraphs.first().map_or(TextAlign::Left, |run| run.style.align);
            let [a, b, c, d, _, _] = text.transform.m;
            let inline = if layout.vertical { (c, d) } else { (a, b) };
            let aligned = |r: Rect| {
                let start = |min: i32, max: i32, direction: f64| if direction >= 0.0 { f64::from(min) } else { f64::from(max) };
                let along = |min: i32, max: i32, direction: f64| match align {
                    TextAlign::Center | TextAlign::JustifyCenter => (f64::from(min) + f64::from(max)) / 2.0,
                    TextAlign::Right | TextAlign::JustifyRight => start(min, max, -direction),
                    _ => start(min, max, direction),
                };
                if inline.0.abs() >= inline.1.abs() {
                    let block = if layout.vertical { b } else { d };
                    Point::new(along(r.x0, r.x1, inline.0), start(r.y0, r.y1, block))
                } else {
                    let block = if layout.vertical { a } else { c };
                    Point::new(start(r.x0, r.x1, block), along(r.y0, r.y1, inline.1))
                }
            };
            let old = aligned(ink);
            let source = aligned(saved);
            text.transform.m[4] += source.x - old.x;
            text.transform.m[5] += source.y - old.y;
        }
    }
    text.keep_cache_on_edit_start = true;
}

fn read_only(mut result: ImportResult, format: &str) -> ImportResult {
    if let Some(layer) = result.document.layers.first_mut() {
        layer.name = "Layer 0".into();
        layer.locks = Default::default();
    }
    result.source_read_only = true;
    result.warnings.push(format!("{format}: opened the full-resolution composite as one editable layer; source layers were not imported"));
    result
}
