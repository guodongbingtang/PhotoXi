use photocraft_doc::{
    BlendMode, Color, Effect, FxCommon, FxPaint, Layer, LayerContent, PixelFormat, StrokeFx, StrokePosition, TextLayer,
    text::{CharStyle, Orientation, ParagraphRun, ParagraphStyle, TextAlign, TextRun, TextShape},
};
use photocraft_geom::{Affine, Point, Size};
use photocraft_raster::{Interrupt, Surface, tile_storage_bytes};

use super::{ipv_record, ipv_string, short_field, uint};
use crate::{IoError, ora::Warnings};

const TEXT_OBJECT: [u8; 4] = [4, 0, 14, 1];
const MAX_OBJECTS: usize = 32;
const MAX_OBJECT_TEXT: usize = 8192;

pub(super) struct Object {
    text: TextLayer,
    canvas_to_box: Affine,
    width: f64,
    height: f64,
    stroke: Option<StrokeFx>,
}

const MAX_STROKE_PIXELS: u64 = 4_000_000;

fn scalar(bytes: &[u8], at: usize) -> Option<f32> {
    let value = f32::from_bits(uint(bytes, at)?);
    (value.is_finite() && value.abs() <= 1_000_000.0).then_some(value)
}

fn object(data: &[u8], size: Size, landscape: bool) -> Option<Object> {
    let header = data.get(4..)?.first_chunk::<4>()?;
    let text_at: usize = match *header {
        [0, 1, 0, 3] => 93,
        [0, 2, 0, 3] => 97,
        _ => return None,
    };
    let (text, tail) = short_field(data.get(text_at..)?)?;
    let (font, style) = short_field(tail)?;
    if text.len() > MAX_OBJECT_TEXT || font.len() > 1024 {
        return None;
    }
    let text = ipv_string(text)?;
    let font = ipv_string(font)?;
    let x = scalar(data, 8)?;
    let y = scalar(data, 12)?;
    let width = scalar(data, 16)?;
    let height = scalar(data, 20)?;
    let sx = scalar(data, 24)?;
    let sy = scalar(data, 28)?;
    let angle = scalar(data, 32)?;
    let opacity = scalar(data, 36)?;
    let font_size = scalar(style, 0)?;
    if width < 0.0 || height < 0.0 || !(0.01..=100_000.0).contains(&font_size) || !(0.0..=1.0).contains(&opacity) {
        return None;
    }
    let mut transform = Affine { m: [f64::from(sx), 0.0, 0.0, f64::from(sy), 0.0, 0.0] }
        .then(&Affine::rotate(f64::from(angle).to_radians()))
        .then(&Affine::translate(f64::from(x), f64::from(y)));
    if landscape {
        transform = transform.then(&Affine { m: [0.0, 1.0, -1.0, 0.0, f64::from(size.height), 0.0] });
    }
    let canvas_to_box = transform.inverse()?;
    let flags = uint(style, 4)?;
    let width_px = scalar(style, 12)? * 0.5 * ((sx as f64 * sy as f64).abs().sqrt() as f32);
    let [r, g, b, a] = *style.get(8..)?.first_chunk::<4>()?;
    let stroke = (width_px > 0.0 && a > 0).then_some(StrokeFx {
        common: FxCommon::new(BlendMode::Normal, f32::from(a) / 255.0 * opacity),
        size: width_px.clamp(0.01, 250.0),
        position: StrokePosition::Outside,
        paint: FxPaint::Color(Color::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)),
        overprint: false,
    });
    let px = scalar(style, 16)?.max(0.0);
    let py = scalar(style, 20)?.max(0.0);
    let tracking = (scalar(style, 24)? * 1000.0).clamp(-10_000.0, 10_000.0);
    let leading = font_size * (1.0 + scalar(style, 28)?).clamp(0.1, 10.0);
    let [r, g, b, a] = *data.get(text_at - 4..)?.first_chunk::<4>()?;
    let color = Color::rgba(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, f32::from(a) / 255.0 * opacity);
    let vertical = flags & 4 != 0;
    let orientation = if vertical { Orientation::Vertical } else { Orientation::Horizontal };
    let box_width = width - 2.0 * px;
    let box_height = height - 2.0 * py;
    let (shape, anchor, align) = if flags & 8 != 0 && box_width > 0.0 && box_height > 0.0 {
        let align = match flags & 3 {
            1 => TextAlign::Center,
            2 => TextAlign::Right,
            _ => TextAlign::Left,
        };
        (TextShape::Box { x: px, y: py, width: box_width, height: box_height }, Affine::IDENTITY, align)
    } else {
        let anchor =
            if vertical { Affine::translate(f64::from(width / 2.0), f64::from(py)) } else { Affine::translate(f64::from(px), f64::from(py + font_size)) };
        (TextShape::Point, anchor, TextAlign::Left)
    };
    let char_style = CharStyle {
        font_family: font.clone(),
        postscript_name: (!font.is_empty()).then_some(font),
        size_pt: font_size,
        color,
        tracking,
        leading_pt: Some(leading),
        ..Default::default()
    };
    let runs = vec![TextRun { len: text.len(), style: char_style }];
    let paragraphs = vec![ParagraphRun { len: text.len(), style: ParagraphStyle { align, ..Default::default() } }];
    let mut text = TextLayer { text, transform: transform.mul(&anchor), runs, paragraphs, shape, orientation, ..Default::default() };
    text.sync_summary();
    Some(Object { text, canvas_to_box, width: f64::from(width), height: f64::from(height), stroke })
}

pub(super) fn objects(payload: &[u8], size: Size, landscape: bool) -> Option<Vec<Object>> {
    let count = usize::try_from(uint(payload, 15)?).ok()?;
    if !(1..=MAX_OBJECTS).contains(&count) {
        return None;
    }
    let mut tail = payload.get(19..)?;
    let mut objects = Vec::with_capacity(count);
    for _ in 0..count {
        let (kind, data, rest) = ipv_record(tail)?;
        if kind != TEXT_OBJECT {
            return None;
        }
        objects.push(object(data, size, landscape)?);
        tail = rest;
    }
    (tail.len() == 4).then_some(objects)
}

fn display_name(layer: &str, text: &TextLayer) -> String {
    text.text.trim().lines().next().filter(|s| !s.is_empty()).map(|s| s.chars().take(80).collect()).unwrap_or_else(|| layer.to_owned())
}

pub(super) fn make_layer(
    name: String,
    source: Surface,
    mut objects: Vec<Object>,
    remaining: &mut u64,
    ctl: &Interrupt,
    warnings: &mut Warnings,
) -> Result<Layer, IoError> {
    if objects.len() == 1
        && let Some(obj) = objects.pop()
    {
        return obj.into_layer(name, source, ctl, warnings);
    }
    let Some((caches, overlapping)) = split(&source, &objects, remaining, ctl)? else {
        warnings.layer(&name, "ibisPaint text objects share a pixel cache that exceeds the split limit. The saved pixels are editable");
        return Ok(Layer::new(name, LayerContent::Raster(source)));
    };
    if overlapping {
        warnings.layer(&name, "ibisPaint text objects share saved pixels in overlapping areas. Their individual appearances may differ when edited");
    }
    let children = objects
        .into_iter()
        .zip(caches)
        .map(|(obj, cache)| {
            let label = display_name(&name, &obj.text);
            obj.into_layer(label, cache, ctl, warnings)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Layer::group(name, children))
}

impl Object {
    fn into_layer(mut self, name: String, mut pixels: Surface, ctl: &Interrupt, warnings: &mut Warnings) -> Result<Layer, IoError> {
        if let Some(stroke) = &self.stroke
            && !separate_outline(&mut pixels, self.text.color, stroke, ctl)?
        {
            self.stroke = None;
            warnings.layer(&name, "ibisPaint text outline could not be separated from the saved pixels");
        }
        self.text.cache = Some(pixels);
        super::super::register_text_pixels(&mut self.text, 72.0);
        let mut layer = Layer::new(name, LayerContent::Text(self.text));
        if let Some(stroke) = self.stroke {
            layer.effects.items.push(Effect::Stroke(stroke));
        }
        Ok(layer)
    }

    fn distance(&self, point: Point) -> (f64, f64) {
        let p = self.canvas_to_box.apply(point);
        let stroke = self.stroke.as_ref().map_or(0.0, |stroke| stroke.size);
        let margin = f64::from(stroke) + 2.0;
        let dx = (p.x - p.x.clamp(-margin, self.width + margin)).abs();
        let dy = (p.y - p.y.clamp(-margin, self.height + margin)).abs();
        let center_x = p.x / self.width.max(1.0) - 0.5;
        let center_y = p.y / self.height.max(1.0) - 0.5;
        (dx.hypot(dy), center_x.hypot(center_y))
    }
}

/// The saved texture combines two solid paints over transparency. Project its
/// premultiplied sample onto the fill/outline colour difference to recover fill
/// alpha. For matching colours use the inside distance of the saved silhouette.
fn separate_outline(pixels: &mut Surface, fill: Color, stroke: &StrokeFx, ctl: &Interrupt) -> Result<bool, IoError> {
    let bounds = pixels.content_bounds();
    if bounds.is_empty() {
        return Ok(true);
    }
    let FxPaint::Color(outline) = &stroke.paint else { return Ok(false) };
    let rect = bounds.inflate(1);
    let (w, h) = (rect.width(), rect.height());
    if u64::from(w) * u64::from(h) > MAX_STROKE_PIXELS {
        return Ok(false);
    }
    let mut samples = pixels.try_to_interleaved(rect).map_err(|e| IoError::OutOfMemory(e.to_string()))?;
    let (fill_rgb, outline_rgb) = (fill.to_rgb(), outline.to_rgb());
    let difference = std::array::from_fn::<_, 3, _>(|i| fill_rgb[i] - outline_rgb[i]);
    let contrast = difference.iter().map(|d| d * d).sum::<f32>();
    let alpha = |sample: &[u8; 4], distance: f32| {
        let opacity = f32::from(sample[3]) / 255.0;
        if contrast >= (8.0f32 / 255.0).powi(2) {
            let along_fill = (0..3).map(|i| (f32::from(sample[i]) / 255.0 - outline_rgb[i]) * difference[i]).sum::<f32>();
            (opacity * along_fill / contrast).clamp(0.0, opacity)
        } else {
            opacity.min((distance - stroke.size + 0.5).clamp(0.0, 1.0))
        }
    };
    let original = samples.as_chunks::<4>().0;
    let distances = (contrast < (8.0f32 / 255.0).powi(2)).then(|| {
        let coverage = original.iter().map(|px| f32::from(px[3]) / 255.0).collect();
        photocraft_compose::effects::distance_field(photocraft_compose::effects::FieldKind::Inside, coverage, w as usize, h as usize, stroke.size)
    });
    let rgb = fill.to_rgba8();
    let mut kept_ink = false;
    for (row, samples) in samples.chunks_exact_mut(w as usize * 4).enumerate() {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        for (x, sample) in samples.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let distance = distances.as_ref().and_then(|d| d.get(row * w as usize + x)).copied().unwrap_or(0.0);
            let a = (alpha(sample, distance) * 255.0).round() as u8;
            kept_ink |= a != 0;
            *sample = [rgb[0], rgb[1], rgb[2], a];
            if a == 0 {
                *sample = [0; 4];
            }
        }
    }
    if kept_ink {
        pixels.try_write_interleaved(rect, &samples).map_err(|e| IoError::OutOfMemory(e.to_string()))?;
        pixels.prune();
    }
    Ok(kept_ink)
}

/// Each saved pixel belongs to exactly one cache, so recompositing the children
/// retains the source texture. In overlapping boxes the archive has only one
/// sample and no ownership data. Assign it to the nearest box center in text space.
fn split(source: &Surface, objects: &[Object], remaining: &mut u64, ctl: &Interrupt) -> Result<Option<(Vec<Surface>, bool)>, IoError> {
    let mut bytes_left = *remaining;
    let mut caches = vec![Surface::new(PixelFormat::RGBA8); objects.len()];
    let mut owners = Vec::new();
    let mut overlapping = false;
    for (coord, tile) in source.tiles() {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        let rect = coord.rect();
        let pixels = tile.try_bytes().map_err(|err| super::error(&err))?;
        let pixels = pixels.as_chunks::<4>().0;
        let len = pixels.len();
        owners.clear();
        owners.resize(len, usize::MAX);
        let mut used = 0u32;
        let width = rect.width() as usize;
        for (at, (owner, _)) in owners.iter_mut().zip(pixels).enumerate().filter(|(_, (_, pixel))| pixel[3] != 0) {
            let point = Point::new(f64::from(rect.x0) + (at % width) as f64 + 0.5, f64::from(rect.y0) + (at / width) as f64 + 0.5);
            let mut best = (f64::INFINITY, f64::INFINITY);
            let mut matches = 0;
            for (index, obj) in objects.iter().enumerate() {
                let distance = obj.distance(point);
                matches += usize::from(distance.0 == 0.0);
                if distance < best {
                    best = distance;
                    *owner = index;
                }
            }
            overlapping |= matches > 1;
            if let Some(bit) = 1u32.checked_shl(*owner as u32) {
                used |= bit;
            }
        }
        for (index, cache) in caches.iter_mut().enumerate().filter(|(i, _)| used & (1u32 << i) != 0) {
            let Some(left) = bytes_left.checked_sub(tile_storage_bytes(rect, &PixelFormat::RGBA8)) else { return Ok(None) };
            bytes_left = left;
            let tile = cache.try_tile_mut(*coord).map_err(|e| IoError::OutOfMemory(e.to_string()))?;
            for ((out, pixel), &owner) in tile.bytes_mut().as_chunks_mut::<4>().0.iter_mut().zip(pixels).zip(&owners) {
                if owner == index {
                    *out = *pixel;
                }
            }
        }
    }
    *remaining = bytes_left;
    Ok(Some((caches, overlapping)))
}
