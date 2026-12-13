//! Procreate uses an NSKeyedArchiver property list in ZIP and Apple LZ4 blocks for each tile.

use std::{
    collections::{BTreeMap, HashSet},
    io::Cursor,
};

use photocraft_codecs::{ChannelLayout, Image, SampleType};
use photocraft_doc::{BlendMode, ColorMode, Document, Layer, LayerContent, LayerId, LayerMask};
use photocraft_format::zip::ZipReader;
use photocraft_geom::{Rect, Size};
use photocraft_raster::Interrupt;
use plist::{
    Dictionary, Value,
    stream::{BinaryReader, Event},
};

use super::{invalid, read_only};
use crate::ora::Warnings;
use crate::{ImportOptions, ImportResult, IoError, flat};

mod text;

const MAX_ARCHIVE: usize = 4 << 20;
const MAX_ARCHIVE_EVENTS: usize = 100_000;
const MAX_ARCHIVE_DEPTH: usize = 32;
const MAX_TILE_EDGE: u32 = 512;
const MAX_TILE_FILE: usize = 2 << 20;
const MAX_TILES: u32 = 32_768;
const MAX_COMPOSITE_BYTES: u64 = 512 << 20;
const LZ4_WINDOW_SIZE: usize = 65_536;
const MAX_LAYERS: usize = 512;

fn procreate_error(reason: &str) -> IoError {
    invalid("Procreate", reason)
}

/// Cap both collection depth and expanded event data before building a `Value` tree. A binary
/// plist may refer to the same collection or string repeatedly through its offset table.
fn parse_archive(bytes: &[u8]) -> Result<Value, IoError> {
    let mut reader = BinaryReader::new(Cursor::new(bytes));
    let mut depth = 0usize;
    let mut payload_left = 4 * MAX_ARCHIVE;
    let bounded = reader.by_ref().take(MAX_ARCHIVE_EVENTS).scan((), |(), event| {
        match &event {
            Ok(Event::StartArray(len) | Event::StartDictionary(len)) => {
                if len.is_some_and(|n| n > MAX_ARCHIVE_EVENTS as u64) {
                    return None;
                }
                depth += 1;
            }
            Ok(Event::EndCollection) => depth = depth.saturating_sub(1),
            Ok(Event::String(s)) => payload_left = payload_left.checked_sub(s.len())?,
            Ok(Event::Data(d)) => payload_left = payload_left.checked_sub(d.len())?,
            _ => {}
        }
        (depth <= MAX_ARCHIVE_DEPTH).then_some(event)
    });
    Value::from_events(bounded).map_err(|e| invalid("Procreate archive", &e.to_string()))
}

struct Composite<'a> {
    uuid: &'a str,
    width: u32,
    height: u32,
    tile_size: u32,
    orientations: [u16; 3],
    dpi: Option<f32>,
    icc: Option<&'a [u8]>,
}

fn get_uint(dict: &Dictionary, key: &str) -> Option<u32> {
    u32::try_from(dict.get(key)?.as_unsigned_integer()?).ok()
}

struct Archive<'a> {
    objects: &'a [Value],
    root: &'a Dictionary,
}

impl<'a> Archive<'a> {
    fn new(value: &'a Value) -> Option<Self> {
        let archive = value.as_dictionary()?;
        if archive.get("$archiver")?.as_string()? != "NSKeyedArchiver" {
            return None;
        }
        let objects = archive.get("$objects")?.as_array()?;
        let root_id = archive.get("$top")?.as_dictionary()?.get("root")?.as_uid()?.get();
        let root = objects.get(usize::try_from(root_id).ok()?)?.as_dictionary()?;
        Some(Self { objects, root })
    }

    fn resolve(&self, value: &'a Value) -> Option<&'a Value> {
        self.objects.get(usize::try_from(value.as_uid()?.get()).ok()?)
    }

    fn dictionary(&self, value: &'a Value) -> Option<&'a Dictionary> {
        self.resolve(value)?.as_dictionary()
    }

    fn array(&self, value: &'a Value) -> Option<&'a [Value]> {
        let array = self.resolve(value)?;
        let items = array.as_array().or_else(|| array.as_dictionary()?.get("NS.objects")?.as_array())?;
        Some(items)
    }

    fn class(&self, dict: &'a Dictionary) -> Option<&'a str> {
        self.dictionary(dict.get("$class")?)?.get("$classname")?.as_string()
    }

    fn uuid(&self, dict: &'a Dictionary) -> Option<&'a str> {
        let uuid = self.resolve(dict.get("UUID")?)?.as_string()?;
        (uuid.len() == 36 && uuid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')).then_some(uuid)
    }
}

fn flag(dict: &Dictionary, key: &str) -> bool {
    dict.get(key).and_then(Value::as_boolean).unwrap_or(false)
}

fn composite_metadata<'a>(archive: &Archive<'a>) -> Option<Composite<'a>> {
    let root = archive.root;
    let layer = archive.dictionary(root.get("composite")?)?;
    let uuid = archive.uuid(layer)?;
    let orientation = match get_uint(root, "orientation").unwrap_or(1) {
        0 | 1 => 1,
        2 => 3,
        3 => 8,
        4 => 6,
        _ => return None,
    };
    let dpi = root.get("SilicaDocumentArchiveDPIKey").and_then(Value::as_real).map(|v| v as f32).filter(|v| v.is_finite() && *v > 0.0);
    let icc = root
        .get("colorProfile")
        .and_then(|v| archive.dictionary(v))
        .and_then(|profile| profile.get("SiColorProfileArchiveICCDataKey"))
        .and_then(Value::as_data);
    Some(Composite {
        uuid,
        width: get_uint(layer, "sizeWidth")?,
        height: get_uint(layer, "sizeHeight")?,
        tile_size: get_uint(root, "tileSize")?,
        orientations: [if flag(root, "flippedHorizontally") { 2 } else { 1 }, if flag(root, "flippedVertically") { 4 } else { 1 }, orientation],
        dpi,
        icc,
    })
}

fn le_length(bytes: &mut &[u8]) -> Option<usize> {
    let (&length, rest) = bytes.split_first_chunk::<4>()?;
    *bytes = rest;
    usize::try_from(u32::from_le_bytes(length)).ok()
}

/// Apple LZ4 streams use compressed (`bv41`) and raw (`bv4-`) blocks. A compressed block can
/// refer back to the preceding decoded bytes in the same tile. Each tile resets the dictionary.
fn decode_tile(mut bytes: &[u8], out: &mut [u8]) -> Option<()> {
    let mut written = 0;
    while let Some((&tag, rest)) = bytes.split_first_chunk::<4>() {
        bytes = rest;
        if &tag == b"bv4$" {
            return (written == out.len() && bytes.is_empty()).then_some(());
        }
        let length = le_length(&mut bytes)?;
        if length == 0 || length > LZ4_WINDOW_SIZE {
            return None;
        }
        let (history, remaining) = out.split_at_mut_checked(written)?;
        let block = remaining.get_mut(..length)?;
        let payload_length = match &tag {
            b"bv41" => le_length(&mut bytes)?,
            b"bv4-" => length,
            _ => return None,
        };
        let (payload, tail) = bytes.split_at_checked(payload_length)?;
        bytes = tail;
        if &tag == b"bv4-" {
            block.copy_from_slice(payload);
        } else if lz4_flex::block::decompress_into_with_dict(payload, block, history.get(written.saturating_sub(LZ4_WINDOW_SIZE)..)?).ok()? != length {
            return None;
        }
        written += length;
    }
    None
}

#[derive(Clone, Copy)]
enum TileKind {
    Composite,
    Paint,
    Mask,
}

fn raster_pixels(zip: &ZipReader<'_>, meta: &Composite<'_>, uuid: &str, kind: TileKind, opts: &ImportOptions, ctl: &Interrupt) -> Result<Vec<u8>, IoError> {
    let (width, height, edge) = (meta.width, meta.height, meta.tile_size);
    let mask = matches!(kind, TileKind::Mask);
    let sparse = !matches!(kind, TileKind::Composite);
    let channels = if mask { 1u32 } else { 4 };
    let layout = if mask { ChannelLayout::Gray } else { ChannelLayout::Rgba };
    let mut limits = flat::decode_limits(opts);
    limits.max_alloc = limits.max_alloc.min(MAX_COMPOSITE_BYTES);
    limits.check(width, height, layout, SampleType::U8)?;
    if !(1..=MAX_TILE_EDGE).contains(&edge) {
        return Err(procreate_error("unsupported tile size"));
    }
    let (columns, rows) = (width.div_ceil(edge), height.div_ceil(edge));
    if columns.saturating_mul(rows) > MAX_TILES {
        return Err(procreate_error("too many composite tiles"));
    }
    let len = usize::try_from(u64::from(width) * u64::from(height) * u64::from(channels)).map_err(|_| procreate_error("composite dimensions overflow"))?;
    if crate::memory::available().is_some_and(|available| (len as u64).saturating_mul(2) > available) {
        return Err(IoError::OutOfMemory("decoding the Procreate composite and its editable layer".into()));
    }
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).map_err(|_| IoError::OutOfMemory("allocating the Procreate composite".into()))?;
    pixels.resize(len, if mask { 255 } else { 0 });
    let mut tile = vec![0; (edge * edge * channels) as usize];
    for y in 0..rows {
        let h = edge.min(height - y * edge);
        for x in 0..columns {
            ctl.check().map_err(|_| IoError::Cancelled)?;
            let w = edge.min(width - x * edge);
            let path = format!("{uuid}/{x}~{y}.lz4");
            let Some(entry) = zip.find(&path) else {
                if sparse {
                    continue;
                }
                return Err(procreate_error("missing composite tile"));
            };
            let encoded = zip.read(entry, MAX_TILE_FILE).map_err(|e| invalid("Procreate image tile", &e.to_string()))?;
            let decoded = tile.get_mut(..(w * h * channels) as usize).ok_or_else(|| procreate_error("invalid tile dimensions"))?;
            decode_tile(&encoded, decoded).ok_or_else(|| procreate_error("invalid LZ4 composite tile"))?;
            // Both tile coordinates and rows inside each tile start at the bottom of the canvas.
            for (row, source) in decoded.chunks_exact((w * channels) as usize).enumerate() {
                let top_row = height as usize - 1 - (y * edge) as usize - row;
                let start = (top_row * width as usize + (x * edge) as usize) * channels as usize;
                let dest = pixels.get_mut(start..start + source.len()).ok_or_else(|| procreate_error("tile lies outside the composite"))?;
                dest.copy_from_slice(source);
            }
        }
        if !sparse {
            ctl.progress(0.8 * (y + 1) as f32 / rows as f32);
        }
    }
    Ok(pixels)
}

fn orient(mut image: Image, meta: &Composite<'_>, ctl: &Interrupt) -> Result<Image, IoError> {
    for orientation in meta.orientations {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        image = image.oriented(orientation)?;
    }
    Ok(image)
}

/// The paint textures use associated alpha. Convert the saved samples to the engine's straight
/// alpha before doing any blending. Fully transparent pixels have no recoverable colour.
fn unpremultiply(pixels: &mut [u8]) {
    for [r, g, b, a] in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(*a);
        if (1..255).contains(&alpha) {
            for c in [r, g, b] {
                *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

fn blend(id: u32) -> Option<BlendMode> {
    use BlendMode::*;
    Some(match id {
        0 => Normal,
        1 => Multiply,
        2 => Screen,
        3 => LinearDodge,
        4 => Lighten,
        5 => Exclusion,
        6 => Difference,
        7 => Subtract,
        8 => LinearBurn,
        9 => ColorDodge,
        10 => ColorBurn,
        11 => Overlay,
        12 => HardLight,
        13 => Color,
        14 => Luminosity,
        15 => Hue,
        16 => Saturation,
        17 => SoftLight,
        19 => Darken,
        20 => HardMix,
        21 => VividLight,
        22 => LinearLight,
        23 => PinLight,
        24 => LighterColor,
        25 => DarkerColor,
        26 => Divide,
        _ => return None,
    })
}

struct LayerReader<'a, 'b, 'c> {
    archive: &'b Archive<'a>,
    zip: &'b ZipReader<'a>,
    meta: &'b Composite<'a>,
    opts: &'b ImportOptions,
    ctl: &'b Interrupt<'c>,
    seen: HashSet<u64>,
    text_copies: BTreeMap<(u64, u64), Vec<(LayerId, Rect)>>,
    available: u64,
    warnings: Warnings,
}

impl<'a> LayerReader<'a, '_, '_> {
    fn stack(&mut self, array: &'a Value, depth: usize) -> Result<Vec<Layer>, IoError> {
        if depth > self.opts.max_group_depth.min(MAX_ARCHIVE_DEPTH) {
            return Err(procreate_error("layer groups exceed the supported depth"));
        }
        let items = self.archive.array(array).ok_or_else(|| procreate_error("invalid layer list"))?;
        if items.len() > MAX_LAYERS {
            return Err(procreate_error("too many layers"));
        }
        items.iter().rev().map(|item| self.layer(item, depth)).collect()
    }

    fn layer(&mut self, reference: &'a Value, depth: usize) -> Result<Layer, IoError> {
        self.ctl.check().map_err(|_| IoError::Cancelled)?;
        let id = reference.as_uid().ok_or_else(|| procreate_error("invalid layer ID"))?.get();
        if self.seen.len() >= MAX_LAYERS || !self.seen.insert(id) {
            return Err(procreate_error("repeated, cyclic or excessive layer references"));
        }
        let dict = self.archive.dictionary(reference).ok_or_else(|| procreate_error("invalid layer metadata"))?;
        let name = dict.get("name").and_then(|value| self.archive.resolve(value)).and_then(Value::as_string).filter(|name| !name.is_empty());
        let mut layer = match self.archive.class(dict) {
            Some("SilicaGroup") => {
                let children = dict.get("children").ok_or_else(|| procreate_error("missing group children"))?;
                let mut group = Layer::group(name.unwrap_or("Group"), self.stack(children, depth + 1)?);
                group.visible = !flag(dict, "isHidden");
                group.clipped = flag(dict, "isClipped");
                group.locks.all = flag(dict, "isLocked");
                if let LayerContent::Group(contents) = &mut group.content {
                    contents.expanded = !flag(dict, "isCollapsed");
                }
                group
            }
            Some("SilicaLayer") => self.raster(dict, name.unwrap_or("Layer"))?,
            _ => return Err(procreate_error("unsupported layer class")),
        };
        layer.opacity = dict.get("opacity").and_then(Value::as_real).filter(|v| v.is_finite()).map_or(1.0, |v| v.clamp(0.0, 1.0) as f32);
        if non_null_ref(dict, "mask") {
            match self.mask(dict) {
                Ok(mask) => layer.mask = Some(mask),
                Err(IoError::Cancelled) => return Err(IoError::Cancelled),
                Err(err) => self.warnings.layer(&layer.name, &err.to_string()),
            }
        }
        Ok(layer)
    }

    fn raster(&mut self, dict: &'a Dictionary, name: &str) -> Result<Layer, IoError> {
        if get_uint(dict, "type").is_some_and(|kind| kind != 0) {
            return Err(procreate_error("unsupported paint layer type"));
        }
        let uuid = self.archive.uuid(dict).ok_or_else(|| procreate_error("invalid layer UUID"))?;
        let meta = self.meta;
        if get_uint(dict, "sizeWidth") != Some(meta.width) || get_uint(dict, "sizeHeight") != Some(meta.height) {
            return Err(procreate_error("layers on a different canvas size are unsupported"));
        }
        let bytes = u64::from(meta.width).saturating_mul(u64::from(meta.height)).saturating_mul(4);
        self.available = self.available.checked_sub(bytes).ok_or_else(|| procreate_error("decoded layers exceed the import memory limit"))?;
        let mut pixels = raster_pixels(self.zip, meta, uuid, TileKind::Paint, self.opts, self.ctl)?;
        unpremultiply(&mut pixels);
        let image = orient(Image::from_u8(meta.width, meta.height, ChannelLayout::Rgba, pixels)?, meta, self.ctl)?;
        let mut surface = flat::image_surface(&image, ChannelLayout::Rgba, SampleType::U8)?;
        surface.prune();
        let mut text_name = String::new();
        let content = match dict.get("text").filter(|_| non_null_ref(dict, "text")) {
            Some(reference) => match text::read(self.archive, meta, reference, dict) {
                Some(mut text) => {
                    text_name = text.text.trim().lines().next().unwrap_or_default().chars().take(80).collect();
                    text.cache = Some(surface);
                    LayerContent::Text(text)
                }
                None => {
                    self.warnings.layer(name, "Procreate text metadata could not be read. The saved pixels are editable");
                    LayerContent::Raster(surface)
                }
            },
            None => LayerContent::Raster(surface),
        };
        let mut layer = Layer::new(if name == "Layer" && !text_name.is_empty() { &text_name } else { name }, content);
        if let LayerContent::Text(text) = &layer.content
            && let Some(text_id) = dict.get("text").and_then(Value::as_uid)
            && let Some(pdf_id) = dict.get("textPDF").and_then(Value::as_uid).filter(|uid| uid.get() != 0)
            && let Some(bounds) = text.cache.as_ref().map(|cache| cache.content_bounds()).filter(|r| !r.is_empty())
        {
            self.text_copies.entry((text_id.get(), pdf_id.get())).or_default().push((layer.id, bounds));
        }
        layer.visible = !flag(dict, "hidden");
        layer.clipped = flag(dict, "clipped");
        layer.locks.all = flag(dict, "locked");
        layer.locks.transparency = flag(dict, "preserve");
        let blend_id = get_uint(dict, "extendedBlend2").or_else(|| get_uint(dict, "extendedBlend")).or_else(|| get_uint(dict, "blend")).unwrap_or(0);
        match blend(blend_id) {
            Some(mode) => layer.blend = mode,
            None => self.warnings.layer(name, &format!("Procreate blend mode {blend_id} opens as Normal")),
        }
        Ok(layer)
    }

    fn mask(&mut self, dict: &'a Dictionary) -> Result<LayerMask, IoError> {
        let mask = self
            .archive
            .dictionary(dict.get("mask").ok_or_else(|| procreate_error("missing layer mask"))?)
            .filter(|mask| get_uint(mask, "type") == Some(3))
            .ok_or_else(|| procreate_error("unsupported layer mask"))?;
        let uuid = self.archive.uuid(mask).ok_or_else(|| procreate_error("invalid mask UUID"))?;
        let meta = self.meta;
        let bytes = u64::from(meta.width) * u64::from(meta.height);
        self.available = self.available.checked_sub(bytes).ok_or_else(|| procreate_error("layer mask exceeds the import memory limit"))?;
        let pixels = raster_pixels(self.zip, meta, uuid, TileKind::Mask, self.opts, self.ctl)?;
        let image = orient(Image::from_u8(meta.width, meta.height, ChannelLayout::Gray, pixels)?, meta, self.ctl)?;
        let mut layer_mask = LayerMask::reveal_all();
        layer_mask.enabled = !flag(mask, "hidden");
        let size = meta.size();
        layer_mask
            .surface
            .try_write_interleaved(Rect::from_xywh(0, 0, size.width, size.height), image.data())
            .map_err(|e| IoError::OutOfMemory(e.to_string()))?;
        layer_mask.surface.prune();
        Ok(layer_mask)
    }
}

fn non_null_ref(dict: &Dictionary, key: &str) -> bool {
    dict.get(key).and_then(Value::as_uid).is_some_and(|id| id.get() != 0)
}

impl Composite<'_> {
    fn size(&self) -> Size {
        if self.orientations.last().is_some_and(|o| *o >= 5) { Size::new(self.height, self.width) } else { Size::new(self.width, self.height) }
    }
}

fn position_text_copies(document: &mut Document, copies: &[(LayerId, Rect)]) {
    let Some((id, _)) = copies.first().filter(|_| copies.len() > 1) else { return };
    let Some(LayerContent::Text(text)) = document.layer(*id).map(|layer| &layer.content) else { return };
    let [_, _, _, _, x, y] = text.transform.m;
    let distance = |r: Rect| {
        let dx = x - x.clamp(f64::from(r.x0), f64::from(r.x1));
        let dy = y - y.clamp(f64::from(r.y0), f64::from(r.y1));
        dx.hypot(dy)
    };
    let Some((_, original)) = copies.iter().min_by(|(_, a), (_, b)| distance(*a).total_cmp(&distance(*b))) else { return };
    for (id, bounds) in copies {
        if let Some(LayerContent::Text(text)) = document.layer_mut(*id).map(|layer| &mut layer.content) {
            text.transform.m[4] += f64::from(bounds.x0) - f64::from(original.x0);
            text.transform.m[5] += f64::from(bounds.y0) - f64::from(original.y0);
        }
    }
}

fn register_text_layers(layers: &mut [Layer], dpi: f32, ctl: &Interrupt) -> Result<(), IoError> {
    for layer in layers {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        match &mut layer.content {
            LayerContent::Text(text) => super::register_text_pixels(text, dpi),
            LayerContent::Group(group) => register_text_layers(&mut group.children, dpi, ctl)?,
            _ => {}
        }
    }
    Ok(())
}

fn layered(name: &str, reader: &mut LayerReader<'_, '_, '_>) -> Result<ImportResult, IoError> {
    let archive = reader.archive;
    let list = archive.root.get("unwrappedLayers").or_else(|| archive.root.get("layers")).ok_or_else(|| procreate_error("no saved layer list"))?;
    let layers = reader.stack(list, 0)?;
    if layers.is_empty() {
        return Err(procreate_error("the saved layer list is empty"));
    }
    let meta = reader.meta;
    let mut document = Document::new(name, meta.size(), ColorMode::Rgb, photocraft_doc::SampleType::U8);
    document.layers = layers.into();
    // Duplicated layers can point at the same text and PDF while retaining their
    // own tile coordinates. Recover the translation from those pixels.
    for copies in reader.text_copies.values() {
        position_text_copies(&mut document, copies);
    }
    document.icc_profile = meta.icc.map(|profile| std::sync::Arc::new(profile.to_vec()));
    if let Some(dpi) = meta.dpi {
        document.resolution_dpi = dpi;
    }
    register_text_layers(&mut document.layers, document.resolution_dpi, reader.ctl)?;
    reader.warnings.note("Procreate: layer compositing can differ from the original; editing history and time-lapse video are not imported");
    Ok(ImportResult { document, warnings: std::mem::take(&mut reader.warnings).finish(), source_read_only: true, preview_only: false })
}

pub(crate) fn import_procreate(name: &str, bytes: &[u8], opts: &ImportOptions, ctl: &Interrupt) -> Result<ImportResult, IoError> {
    let zip = ZipReader::new(bytes).map_err(|e| invalid("Procreate", &e.to_string()))?;
    let archive = zip.read_by_name("Document.archive", MAX_ARCHIVE).map_err(|e| invalid("Procreate archive", &e.to_string()))?;
    let value = parse_archive(&archive)?;
    let archive = Archive::new(&value).ok_or_else(|| procreate_error("invalid keyed archive"))?;
    let meta = composite_metadata(&archive).ok_or_else(|| procreate_error("unsupported or incomplete composite metadata"))?;
    let available = crate::memory::available().unwrap_or(u64::MAX) / 2;
    let available = available.min(flat::decode_limits(opts).max_alloc).min(MAX_COMPOSITE_BYTES);
    let mut reader = LayerReader {
        archive: &archive,
        zip: &zip,
        meta: &meta,
        opts,
        ctl,
        seen: HashSet::new(),
        text_copies: BTreeMap::new(),
        available,
        warnings: Warnings::default(),
    };
    let layer_error = match layered(name, &mut reader) {
        Ok(result) => return Ok(result),
        Err(IoError::Cancelled) => return Err(IoError::Cancelled),
        Err(e) => e,
    };
    let mut pixels = raster_pixels(&zip, &meta, meta.uuid, TileKind::Composite, opts, ctl)?;
    unpremultiply(&mut pixels);
    let mut image = Image::from_u8(meta.width, meta.height, ChannelLayout::Rgba, pixels)?.with_icc(meta.icc.map(<[u8]>::to_vec));
    image.meta.dpi = meta.dpi.map(|dpi| (dpi, dpi));
    let mut result = read_only(flat::image_to_document_with(name, &orient(image, &meta, ctl)?, ctl)?, "Procreate");
    result.warnings.push(layer_error.to_string());
    Ok(result)
}
