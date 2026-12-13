//! Pattern Fill dialog controls and its tiled preview. Document edits stay in the host.

use craft::draw::ui::pattern::PatternFillOptions;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, CanvasGesture, Gap, Props as _, Sampler as _, Show as _, ShowContainer as _, Sizing, clicked};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id};
use craft::ui::display::{Picture, PictureSize};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::patterns::form_dialogs::{DialogFields, FormDialog, Param, ParamKind, ParamRows};
use craft::ui::patterns::presets::{PresetFns, PresetPicker, PresetRowMenu, PresetSource, PresetState};
use craft::ui::primitives::ContentPainterCx;
use craft::ui::runtime::env::UnitKind;
use egui::{Color32, Mesh, Rect, TextureHandle, Ui, pos2};
use photocraft_compose::pattern::Placement;
use photocraft_doc::Pattern;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::dialogs::layer_style::{pattern_presets, pattern_rows, picker_patterns};
use crate::panels::preset_browser::pattern_tile_texture;

const ANGLE_RANGE: std::ops::RangeInclusive<f64> = -180.0..=180.0;

pub(crate) struct PatternFillDialog {
    options: PatternFillOptions,
    presets: PresetSource<'static, String>,
    patterns: Vec<PreviewPattern>,
    picker: PresetState<String>,
    preview: Option<(String, TextureHandle)>,
    canvas: egui::Id,
    open: bool,
}

struct PreviewPattern {
    pattern: Pattern,
    /// Saved presets may hold reduced pixels while retaining the original repeat interval.
    size: (u32, u32),
}

impl PatternFillDialog {
    pub(super) fn new(app: &PhotocraftApp, options: PatternFillOptions, canvas: egui::Id) -> Self {
        let in_doc = app.session.active().map(|st| st.doc.patterns.as_slice()).unwrap_or_default();
        let patterns = picker_patterns(app)
            .into_iter()
            .map(|pattern| {
                let mut size = (pattern.width, pattern.height);
                if !in_doc.iter().any(|p| p.id == pattern.id)
                    && let Some(original) = app.session.patterns.stored.get(&pattern.id)
                {
                    size = *original;
                }
                PreviewPattern { pattern: pattern.clone(), size }
            })
            .collect();
        let presets = PresetSource::new(pattern_presets(app, app.ctx()), PresetFns::new(pattern_rows));
        Self { options, presets, patterns, picker: PresetState::default(), preview: None, canvas, open: true }
    }

    pub(crate) fn current(&self) -> &PatternFillOptions {
        &self.options
    }

    pub(super) fn set_phase(&mut self, phase: [f64; 2]) {
        self.options.phase = phase;
    }
}

impl StackDialog for PatternFillDialog {
    type Result = PatternFillOptions;

    fn id(&self) -> DialogId {
        dialog_id("patternFill")
    }

    fn key(&self) -> Option<&str> {
        Some("patternFill")
    }

    fn json_fields(&self) -> Option<Value> {
        let o = &self.options;
        Some(json!({"pattern": o.pattern, "scale": o.scale, "angle": o.angle, "link": o.link, "phase": o.phase, "colors": null}))
    }

    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let rejects = || FieldRefusal::Rejects(&value).message(field);
        let bounded = |range: std::ops::RangeInclusive<f64>| value.as_f64().map(|number| number.clamp(*range.start(), *range.end())).ok_or_else(rejects);
        match field {
            "pattern" => {
                let id = value.as_str().filter(|id| self.patterns.iter().any(|item| item.pattern.id == *id)).ok_or_else(rejects)?;
                self.options.pattern = id.to_owned();
            }
            "scale" => self.options.scale = bounded(PatternFillOptions::SCALE)?,
            "angle" => self.options.angle = bounded(ANGLE_RANGE)?,
            "link" => self.options.link = value.as_bool().ok_or_else(rejects)?,
            "phase" => self.options.phase = serde_json::from_value(value.clone()).map_err(|_| rejects())?,
            "colors" => return Err(FieldRefusal::Inactive.message(field)),
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }

    fn confirm(&mut self, _: &egui::Context) -> Option<Self::Result> {
        Some(self.options.clone())
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Self::Result>> {
        let Self { options, presets, patterns, picker, preview, canvas, open } = self;
        let shown = FormDialog::new(tl!("Pattern Fill"), Bind::bound(options)).opened(Bind::bound(open)).show(ui, |ui, cx, value| {
            if value.link {
                cx.pass_canvas_gesture(*canvas, CanvasGesture::PRIMARY);
            }
            Stack::new()
                .gap(Gap::Stack)
                .show(ui, |ui, _| {
                    let parsed = parameter_rows(ui, value);
                    Row::new().gap(Gap::Item).show(ui, |ui, _| {
                        Checkbox::new(Bind::bound(&mut value.link)).label(tl!("Link with Layer")).show(ui);
                        if clicked(&Button::new(tl!("Snap to Origin")).show(ui)) {
                            value.phase = [0.0, 0.0];
                        }
                    });
                    Row::new().gap(Gap::Item).show(ui, |ui, _| {
                        show_preview(ui, value, patterns, preview);
                        let picked = PresetPicker::pattern(tl!("Pattern"), Bind::given(Some(value.pattern.clone())), presets, Bind::bound(picker))
                            .face_sizing(Sizing::Content)
                            .row_menu(PresetRowMenu::Off)
                            .automation_key("patternFill.pattern")
                            .show(ui)
                            .picked;
                        if let Some(pattern) = picked.filter(|pattern| *pattern != value.pattern) {
                            value.pattern = pattern;
                            ui.ctx().request_repaint();
                        }
                    });
                    parsed
                })
                .inner
                .unwrap_or(true)
        });
        shown.accepted.map(DialogResult::Ok).or(shown.closed.map(|_| DialogResult::Cancel))
    }
}

/// The same dial and numeric field that Layer Style uses for Bevel & Emboss.
fn parameter_rows(ui: &mut Ui, value: &mut PatternFillOptions) -> bool {
    let scale = PatternFillOptions::SCALE;
    let params = [
        Param::new("angle", tl!("Angle"), ParamKind::angle_in(*ANGLE_RANGE.start(), *ANGLE_RANGE.end(), 0.0, 2)),
        Param::new("scale", tl!("Scale"), ParamKind::number(Some(*scale.start()), Some(*scale.end()), 100.0, 1.0, 2)).unit(UnitKind::Percent),
    ];
    let mut fields = DialogFields::from_pairs([("angle", value.angle), ("scale", value.scale)]);
    let rows = ParamRows::new(tl!("Pattern Fill"), &params, Bind::bound(&mut fields)).gap(Gap::Stack).automation_prefix("patternFill").show(ui);
    // Redrawing must never normalize values carried by an imported document.
    for field in rows.edited {
        match field.as_str() {
            "angle" => value.angle = fields.number("angle").unwrap_or(value.angle),
            "scale" => value.scale = fields.number("scale").unwrap_or(value.scale),
            _ => {}
        }
    }
    !rows.unparsed
}

fn show_preview(ui: &mut Ui, value: &PatternFillOptions, patterns: &[PreviewPattern], preview: &mut Option<(String, TextureHandle)>) {
    let pattern = patterns.iter().find(|item| item.pattern.id == value.pattern);
    if preview.as_ref().is_none_or(|(id, _)| *id != value.pattern) {
        *preview = pattern.map(|item| (value.pattern.clone(), pattern_tile_texture(ui.ctx(), &item.pattern)));
    }
    Picture::painter(tl!("Pattern Preview"), ThumbAspect::new(5, 2), |cx, rect| {
        cx.checker(rect);
        if let (Some(item), Some((_, texture))) = (pattern, preview.as_ref()) {
            paint_preview(cx, rect, texture, item.size, value);
        }
    })
    .extent(PictureSize::Sample(ThumbSize::Large))
    .show(ui);
}

fn paint_preview(cx: &ContentPainterCx<'_>, rect: Rect, texture: &TextureHandle, (width, height): (u32, u32), value: &PatternFillOptions) {
    let placement =
        Placement::anchored((0.0, 0.0), value.link, (value.phase[0] as f32, value.phase[1] as f32), (value.scale / 100.0) as f32, value.angle as f32);
    let mut mesh = Mesh::with_texture(texture.id());
    for pos in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()] {
        let (x, y) = placement.map(f64::from(pos.x - rect.min.x), f64::from(pos.y - rect.min.y));
        let uv = pos2((x / f64::from(width.max(1))) as f32, (y / f64::from(height.max(1))) as f32);
        if !uv.is_finite() {
            return;
        }
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    cx.data_shapes([egui::Shape::mesh(mesh)]);
}
