//! ibisPaint project records, observed from files written by ibisPaint.

use std::collections::{BTreeMap, HashSet};

use photocraft_codecs::{ChannelLayout, DecodeOptions, Format, Image, SampleType, decode_as_with};
use photocraft_doc::{BlendMode, Layer, LayerContent, PixelFormat};
use photocraft_geom::{Rect, Size};
use photocraft_raster::{Interrupt, Surface};

use super::{invalid, read_only};
use crate::{ImportOptions, ImportResult, IoError, flat};

mod text;

const IPV_HEADER: [u8; 4] = [1, 0, 1, 0];
const IPV_IMAGE: [u8; 4] = [1, 0, 5, 0];
const IPV_STATE: [u8; 4] = [1, 0, 6, 0];
const IPV_VECTOR_IMAGE: [u8; 4] = [1, 0, 9, 0];
const RASTER: [u8; 4] = [3, 0, 4, 2];
const GROUP: [u8; 4] = [3, 0, 4, 3];
const IPV_COMPOSITE: [u8; 8] = [255, 255, 255, 255, 0, 0, 0, 0];
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const MAX_LAYERS: usize = 512;
const MAX_LAYER_BYTES: u64 = 512 << 20;

pub(crate) fn is_ipv(bytes: &[u8]) -> bool {
    bytes.starts_with(&IPV_HEADER)
}

type IpvRecord<'a> = ([u8; 4], &'a [u8], &'a [u8]);

#[derive(Default)]
struct SavedLayers<'a> {
    table: &'a [u8],
    images: BTreeMap<u32, &'a [u8]>,
    objects: BTreeMap<u32, &'a [u8]>,
    composite: Option<&'a [u8]>,
}

fn error(reason: &str) -> IoError {
    invalid("ibisPaint", reason)
}

fn uint(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk::<4>()?))
}

fn short_field(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&count, bytes) = bytes.split_first_chunk::<2>()?;
    bytes.split_at_checked(usize::from(u16::from_be_bytes(count)))
}

fn ipv_record(bytes: &[u8]) -> Option<IpvRecord<'_>> {
    let (&kind, rest) = bytes.split_first_chunk::<4>()?;
    let (&length, rest) = rest.split_first_chunk::<4>()?;
    let length = u32::from_be_bytes(length);
    let (payload, rest) = rest.split_at_checked(usize::try_from(length).ok()?)?;
    let (&previous, rest) = rest.split_first_chunk::<4>()?;
    // Each record ends with its backwards offset, measured from the start of that offset field.
    (i64::from(i32::from_be_bytes(previous)) == -(8 + i64::from(length))).then_some((kind, payload, rest))
}

pub(crate) fn import_ipv(name: &str, bytes: &[u8], opts: &ImportOptions, ctl: &Interrupt) -> Result<ImportResult, IoError> {
    let (kind, header, mut rest) = ipv_record(bytes).ok_or_else(|| error("invalid project header"))?;
    if kind != IPV_HEADER || header.len() < 16 {
        return Err(error("invalid project header"));
    }
    let width = uint(header, 8).ok_or_else(|| error("missing canvas width"))?;
    let height = uint(header, 12).ok_or_else(|| error("missing canvas height"))?;
    let size = Size::new(width, height);
    let mut composite = None;
    let mut state = None;
    let mut transaction = SavedLayers::default();
    while !rest.is_empty() {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        let (kind, payload, next) = ipv_record(rest).ok_or_else(|| error("incomplete project record"))?;
        rest = next;
        if kind == IPV_VECTOR_IMAGE
            && let Some(id) = uint(payload, 8)
        {
            if transaction.objects.len() >= 4 * MAX_LAYERS && !transaction.objects.contains_key(&id) {
                return Err(error("too many saved object lists"));
            }
            transaction.objects.insert(id, payload);
        }
        if kind == IPV_IMAGE
            && uint(payload, 12) == Some(1)
            && let Some(id) = uint(payload, 8)
        {
            if transaction.images.len() >= 4 * MAX_LAYERS && !transaction.images.contains_key(&id) {
                return Err(error("too many saved layer images"));
            }
            let image = payload.get(22..).ok_or_else(|| error("invalid layer image record"))?;
            if uint(payload, 18).map(u64::from) != Some(image.len() as u64) {
                return Err(error("invalid layer image length"));
            }
            transaction.images.insert(id, image);
        }
        if kind == IPV_IMAGE
            && let Some(tail) = payload.get(8..).and_then(|fields| fields.strip_prefix(&IPV_COMPOSITE))
        {
            let (&length, png) = tail.split_first_chunk::<6>().ok_or_else(|| error("truncated composite record"))?;
            let [a, b, c, d, e, f] = length;
            if u64::from_be_bytes([0, 0, a, b, c, d, e, f]) != png.len() as u64 || !png.starts_with(PNG_MAGIC) {
                return Err(error("invalid composite PNG"));
            }
            // The latest composite replaces older renders if the project has more than one.
            composite = Some(png);
            transaction.composite = composite;
        }
        if kind == IPV_STATE {
            transaction.table = payload;
            state = Some(std::mem::take(&mut transaction));
        }
    }
    let png = state
        .as_ref()
        .and_then(|save| save.composite)
        .or(composite)
        .ok_or_else(|| error("no saved full-resolution composite; export the artwork to PNG or PSD in ibisPaint"))?;
    let mut result = flat::import_flat_with_options(name, png, opts, ctl)?;
    let layers = state.ok_or_else(|| error("no saved layer list")).and_then(|saved| {
        let mut warnings = crate::ora::Warnings::default();
        let layers = layer_stack(&saved, size, result.document.size, opts, ctl, &mut warnings)?;
        Ok((layers, warnings.finish()))
    });
    match layers {
        Ok((layers, warnings)) => {
            result.source_read_only = true;
            result.document.layers = layers.into();
            result.warnings.extend(warnings);
            Ok(result)
        }
        Err(IoError::Cancelled) => Err(IoError::Cancelled),
        Err(e) => {
            let mut result = read_only(result, "ibisPaint");
            if let Some(layer) = result.document.layers.first_mut() {
                layer.name = "图层1".into();
            }
            result.warnings.push(e.to_string());
            Ok(result)
        }
    }
}

struct LayerInfo {
    id: u32,
    group: bool,
    opacity: f32,
    flags: u8,
    blend: u32,
    parent: u32,
    name: String,
}

const PAPER: u32 = u32::MAX;
const ROOT: u32 = (-5i32) as u32;

/// Java-style modified UTF-8 stores NUL as C0 80 and supplementary characters
/// as two encoded UTF-16 surrogates. Standard UTF-8 also occurs in project names.
fn ipv_string(mut bytes: &[u8]) -> Option<String> {
    let mut out = String::with_capacity(bytes.len());
    loop {
        match std::str::from_utf8(bytes) {
            Ok(valid) => {
                out.push_str(valid);
                return Some(out);
            }
            Err(e) => {
                let (valid, rest) = bytes.split_at_checked(e.valid_up_to())?;
                out.push_str(std::str::from_utf8(valid).ok()?);
                if let Some(tail) = rest.strip_prefix(&[0xc0, 0x80]) {
                    out.push('\0');
                    bytes = tail;
                } else {
                    let (&[0xed, a, b, 0xed, c, d], tail) = rest.split_first_chunk::<6>()? else { return None };
                    if !(0xa0..=0xaf).contains(&a) || !(0xb0..=0xbf).contains(&c) || b >> 6 != 2 || d >> 6 != 2 {
                        return None;
                    }
                    let high = (u32::from(a & 15) << 6) | u32::from(b & 63);
                    let low = (u32::from(c & 15) << 6) | u32::from(d & 63);
                    out.push(char::from_u32(0x10000 + (high << 10) + low)?);
                    bytes = tail;
                }
            }
        }
    }
}

fn layer_table(state: &[u8], size: Size) -> Option<(Vec<LayerInfo>, bool)> {
    // The state has two length-prefixed names, timestamps and a repeated canvas size,
    // followed by the display name and the ordered layer table.
    // These fields are unused and can contain modified UTF-8, including a two-byte NUL.
    let (_, tail) = short_field(state.get(4..)?)?;
    let (_, tail) = short_field(tail)?;
    if uint(tail, 50)? != size.width || uint(tail, 54)? != size.height {
        return None;
    }
    let landscape = u64::from_be_bytes(*tail.first_chunk()?) == 1 && size.width < size.height;
    let (_, tail) = short_field(tail.get(58..)?)?;
    let count = usize::try_from(uint(tail, 10)?).ok()?;
    if !(1..=MAX_LAYERS).contains(&count) {
        return None;
    }
    let mut tail = tail.get(14..)?;
    let mut entries = Vec::with_capacity(count);
    let mut used = HashSet::with_capacity(count);
    for _ in 0..count {
        let (tag, data, rest) = ipv_record(tail)?;
        let id = uint(data, 0)?;
        let opacity = f32::from_bits(uint(data, 5)?);
        if !matches!(tag, RASTER | GROUP) || id == ROOT || (id == PAPER && tag == GROUP) || !(0.0..=1.0).contains(&opacity) || !used.insert(id) {
            return None;
        }
        let (name, fields) = short_field(data.get(21..)?)?;
        entries.push(LayerInfo {
            id,
            group: tag == GROUP,
            opacity,
            flags: *data.get(4)?,
            blend: uint(data, 9)?,
            parent: if id == PAPER { ROOT } else { uint(fields, 8)? },
            name: ipv_string(name)?,
        });
        tail = rest;
    }
    Some((entries, landscape))
}

struct LayerImage<'a> {
    rect: Rect,
    packed_size: Size,
    padding: usize,
    runs: &'a [[u8; 4]],
    default: [u8; 4],
    png: &'a [u8],
}

/// In an RPNG the PNG is a buffer of consecutive stored pixels. The alternating skip and copy
/// counts place those pixels back into a larger, cropped rectangle on the source canvas.
fn layer_png(bytes: &[u8], size: Size) -> Option<LayerImage<'_>> {
    let header = bytes.strip_prefix(b"RPNG")?;
    let len = usize::try_from(uint(header, 0)?).ok()?;
    let (record, payload) = header.get(4..)?.split_at_checked(len)?;
    if uint(record, 5)? != size.width || uint(record, 9)? != size.height {
        return None;
    }
    let (x, y) = (uint(record, 21)?, uint(record, 25)?);
    let (w, h) = (uint(record, 13)?, uint(record, 17)?);
    if x.checked_add(w)? > size.width || y.checked_add(h)? > size.height || w == 0 || h == 0 {
        return None;
    }
    let run_len = usize::try_from(uint(payload, 0)?).ok()?;
    let (auxiliary, tail) = payload.get(4..)?.split_at_checked(run_len)?;
    let (runs, excess) = auxiliary.as_chunks::<4>();
    if !excess.is_empty() {
        return None;
    }
    let png = tail.get(4..)?;
    if usize::try_from(uint(tail, 0)?).ok()? != png.len() || !png.starts_with(PNG_MAGIC) {
        return None;
    }
    Some(LayerImage {
        rect: Rect::from_xywh(i32::try_from(x).ok()?, i32::try_from(y).ok()?, w, h),
        packed_size: Size::new(uint(record, 29)?, uint(record, 33)?),
        padding: usize::try_from(uint(record, 37)?).ok()?,
        runs,
        default: *record.get(41..)?.first_chunk()?,
        png,
    })
}

fn unpack(image: &LayerImage<'_>, mut packed: &[[u8; 4]], mut out: &mut [[u8; 4]], ctl: &Interrupt) -> Result<(), IoError> {
    for &[a, b, c, d] in image.runs {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        let skip = usize::from(u16::from_be_bytes([a, b]));
        let count = usize::from(u16::from_be_bytes([c, d]));
        let (clear, rest) = out.split_at_mut_checked(skip).ok_or_else(|| error("invalid RPNG skip length"))?;
        let (dest, rest) = rest.split_at_mut_checked(count).ok_or_else(|| error("invalid RPNG copy length"))?;
        let (pixels, source) = packed.split_at_checked(count).ok_or_else(|| error("RPNG runs require more than the saved PNG pixels"))?;
        clear.fill(image.default);
        dest.copy_from_slice(pixels);
        out = rest;
        packed = source;
    }
    if !out.is_empty() || packed.len() != image.padding {
        return Err(error("RPNG run sizes do not match the saved crop and pixel buffer"));
    }
    Ok(())
}

struct LayerReader<'a, 'b, 'c> {
    size: Size,
    landscape: bool,
    snapshots: &'b BTreeMap<u32, &'a [u8]>,
    objects: &'b BTreeMap<u32, &'a [u8]>,
    children: BTreeMap<u32, Vec<LayerInfo>>,
    opts: &'b ImportOptions,
    ctl: &'b Interrupt<'c>,
    remaining: u64,
    warnings: &'b mut crate::ora::Warnings,
}

impl LayerReader<'_, '_, '_> {
    fn stack(&mut self, parent: u32, depth: usize) -> Result<Vec<Layer>, IoError> {
        if depth > self.opts.max_group_depth.min(32) {
            return Err(error("layer groups exceed the supported depth"));
        }
        let children = self.children.remove(&parent).unwrap_or_default();
        children.into_iter().map(|child| self.layer(child, depth)).collect()
    }

    fn layer(&mut self, info: LayerInfo, depth: usize) -> Result<Layer, IoError> {
        self.ctl.check().map_err(|_| IoError::Cancelled)?;
        let name = if info.name.is_empty() {
            format!("图层{}", info.id)
        } else if let Some(number) = info.name.strip_prefix("Layer ").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            format!("图层{number}")
        } else {
            info.name
        };
        let mut layer = if info.group {
            Layer::group(name, self.stack(info.id, depth + 1)?)
        } else {
            let surface = self.raster(info.id)?;
            let objects = self.objects.get(&info.id).and_then(|bytes| text::objects(bytes, self.size, self.landscape));
            if let Some(objects) = objects {
                text::make_layer(name, surface, objects, &mut self.remaining, self.ctl, self.warnings)?
            } else {
                if info.flags & 0x20 != 0 || self.objects.contains_key(&info.id) {
                    self.warnings.layer(&name, "ibisPaint text or drawings with unsupported object data open as editable pixels");
                }
                Layer::new(name, LayerContent::Raster(surface))
            }
        };
        layer.visible = info.flags & 1 != 0;
        layer.clipped = info.flags & 2 != 0;
        layer.opacity = info.opacity;
        match blend(info.blend) {
            Some(mode) => layer.blend = mode,
            None => self.warnings.layer(&layer.name, &format!("ibisPaint blend mode {} opens using the default blend mode", info.blend)),
        }
        Ok(layer)
    }

    fn raster(&mut self, id: u32) -> Result<Surface, IoError> {
        let mut surface = Surface::new(PixelFormat::RGBA8);
        let bytes = self.snapshots.get(&id).ok_or_else(|| error("a source layer has no image in the last save"))?;
        if bytes.is_empty() {
            return Ok(surface);
        }
        let packed = layer_png(bytes, self.size).ok_or_else(|| error("unsupported saved layer image"))?;
        let rect = packed.rect;
        let pixels = u64::from(rect.width()) * u64::from(rect.height());
        let mut limits = flat::decode_limits(self.opts);
        limits.max_width = limits.max_width.min(packed.packed_size.width);
        limits.max_height = limits.max_height.min(packed.packed_size.height);
        limits.max_alloc = limits.max_alloc.min(self.remaining);
        self.remaining = self.remaining.checked_sub(pixels.saturating_mul(4)).ok_or_else(|| error("decoded layers exceed the import memory limit"))?;
        let image = decode_as_with(Format::Png, packed.png, &DecodeOptions { limits, ..Default::default() })?;
        if image.dimensions() != (packed.packed_size.width, packed.packed_size.height)
            || image.sample_type() != SampleType::U8
            || image.layout() != ChannelLayout::Rgba
        {
            return Err(error("unsupported packed PNG dimensions or pixel format"));
        }
        let count = usize::try_from(pixels).map_err(|_| error("RPNG crop is too large"))?;
        let mut decoded = Vec::new();
        decoded.try_reserve_exact(count).map_err(|_| IoError::OutOfMemory("decoding ibisPaint layer".into()))?;
        decoded.resize(count, [0; 4]);
        let image = image.oriented(4)?;
        unpack(&packed, image.data().as_chunks::<4>().0, &mut decoded, self.ctl)?;
        let (x, y) = (rect.x0, rect.y0);
        let (w, h) = (rect.width(), rect.height());
        let (dest, orientation) = if self.landscape {
            // Transposing bottom-up rows turns the top-down crop clockwise.
            (Rect::from_xywh(y, x, h, w), 5)
        } else {
            let top = i32::try_from(self.size.height).map_err(|_| error("canvas height is too large"))? - rect.y1;
            (Rect::from_xywh(x, top, w, h), 4)
        };
        self.ctl.check().map_err(|_| IoError::Cancelled)?;
        let image = Image::from_u8(w, h, ChannelLayout::Rgba, decoded.into_flattened())?.oriented(orientation)?;
        surface.try_write_interleaved(dest, image.data()).map_err(|e| IoError::OutOfMemory(e.to_string()))?;
        surface.prune();
        Ok(surface)
    }
}

fn blend(id: u32) -> Option<BlendMode> {
    use BlendMode::*;
    Some(match id {
        0 => Normal,
        1 | 19 => LinearDodge,
        2 => Multiply,
        5 => Overlay,
        7 => Subtract,
        9 => Screen,
        13 => Darken,
        14 => ColorBurn,
        15 => LinearBurn,
        16 => DarkerColor,
        17 => Lighten,
        18 => ColorDodge,
        20 => LighterColor,
        21 => SoftLight,
        22 => HardLight,
        23 | 42 => VividLight,
        24 => LinearLight,
        25 => PinLight,
        26 | 43 => HardMix,
        27 => Difference,
        28 => Exclusion,
        29 => Divide,
        30 | 39 => Hue,
        31 | 40 => Saturation,
        32 | 41 => Color,
        33 | 37 => Luminosity,
        _ => return None,
    })
}

fn layer_stack(
    saved: &SavedLayers<'_>,
    size: Size,
    display: Size,
    opts: &ImportOptions,
    ctl: &Interrupt,
    warnings: &mut crate::ora::Warnings,
) -> Result<Vec<Layer>, IoError> {
    let (entries, landscape) = layer_table(saved.table, size).ok_or_else(|| error("unrecognized saved layer table"))?;
    let expected = if landscape { Size::new(size.height, size.width) } else { size };
    if display != expected {
        return Err(error("saved composite dimensions differ from the canvas"));
    }
    let groups: HashSet<_> = entries.iter().filter(|e| e.group).map(|e| e.id).collect();
    let mut children: BTreeMap<_, Vec<_>> = BTreeMap::new();
    // The table is bottom-to-top. The paper sentinel stores the canvas background toggle.
    for entry in entries {
        if entry.id == PAPER {
            continue;
        }
        if entry.parent != ROOT && !groups.contains(&entry.parent) {
            return Err(error("invalid parent group in saved layer table"));
        }
        children.entry(entry.parent).or_default().push(entry);
    }
    let remaining = (crate::memory::available().unwrap_or(u64::MAX) / 2).min(flat::decode_limits(opts).max_alloc).min(MAX_LAYER_BYTES);
    let mut reader = LayerReader { size, landscape, snapshots: &saved.images, objects: &saved.objects, children, opts, ctl, remaining, warnings };
    let layers = reader.stack(ROOT, 0)?;
    if !reader.children.is_empty() {
        return Err(error("the saved layer groups do not form a tree"));
    }
    Ok(layers)
}
