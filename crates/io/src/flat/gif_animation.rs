//! Editable GIF import and the animation export shared by Save/Export As and Save for Web.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use super::{
    CSample, ChannelLayout, ColorMode, Document, ExportOptions, ExportResult, Format, Interrupt, IoError, PixelFormat, SampleType, Size, apply_flat_format,
    codecs, decode_limits, document_to_image_for_with_renderer, image_to_document_with, prepare_flat, strip_xmp, surface_bytes,
};
use crate::{ImportOptions, ImportResult};
use codecs::web::GifFrame;
use photocraft_doc::{GifAnimation, GifFrameTiming, Layer, LayerContent, LayerId};
use photocraft_geom::Affine;
use photocraft_raster::Surface;

/// Import GIF frames as full-canvas pixel layers in playback order, with the first frame visible.
pub(super) fn import_layers(name: &str, bytes: &[u8], opts: &ImportOptions, ctl: &Interrupt) -> Result<ImportResult, IoError> {
    ctl.check().map_err(|_| IoError::Cancelled)?;
    let (w, h) = codecs::probe_size(bytes)?;
    let mut limits = decode_limits(opts);
    limits.check(w, h, ChannelLayout::Rgba, CSample::U8)?;
    let decoded = u64::from(w) * u64::from(h) * 4;
    let tiled = surface_bytes(w, h, PixelFormat::new(ColorMode::Rgb, SampleType::U8, true));
    // The decoder holds all frames at once, then each needs a tile surface. Budget for both.
    let budget = crate::memory::resolve_budget(crate::memory::MemorySnapshot::current(), None).soft_limit;
    let max_frames = budget.saturating_sub(decoded.saturating_mul(3)) / decoded.saturating_add(tiled).max(1);
    limits.max_alloc = limits.max_alloc.min(max_frames.saturating_mul(decoded));
    let frames = codecs::decode_gif_frames(bytes, &codecs::DecodeOptions { limits, ..Default::default() })?;
    let count = frames.len();
    let truncated = frames.iter().any(|frame| frame.image.warnings.iter().any(|w| matches!(w, codecs::DecodeWarning::Truncated { .. })));
    ctl.check().map_err(|_| IoError::Cancelled)?;
    ctl.progress(0.6);
    let mut result: Option<ImportResult> = None;
    let mut timings = Vec::with_capacity(count);
    for (i, frame) in frames.into_iter().enumerate() {
        let cancel = || ctl.cancelled();
        let progress = |fraction| ctl.progress(0.6 + 0.35 * (i as f32 + fraction) / count.max(1) as f32);
        let frame_ctl = Interrupt::new(&cancel, &progress);
        let mut r = image_to_document_with(name, &frame.image, &frame_ctl)?;
        if count == 1 {
            apply_flat_format(&mut r, bytes, Some(Format::Gif), Some(&frame.image))?;
        } else {
            let layer = r.document.layers.first_mut().ok_or_else(|| IoError::Unsupported("the GIF frame has no pixel layer".into()))?;
            // Frame palettes can differ, so keep every frame in RGB/8.
            layer.name = format!("Layer {}", i + 1);
            layer.visible = i == 0;
            timings.push(GifFrameTiming { layer: layer.id, delay_cs: u16::try_from(frame.delay_ms / 10).unwrap_or(u16::MAX) });
        }
        if let Some(out) = result.as_mut() {
            out.document.layers.append(&mut r.document.layers);
            for warning in r.warnings {
                if !out.warnings.contains(&warning) {
                    out.warnings.push(warning);
                }
            }
        } else {
            result = Some(r);
        }
        ctl.check().map_err(|_| IoError::Cancelled)?;
        ctl.progress(0.6 + 0.35 * (i + 1) as f32 / count.max(1) as f32);
    }
    let mut r = result.ok_or_else(|| IoError::Unsupported("the GIF contains no readable frames".into()))?;
    // Keep Save As protection for the original, including an animation recovered only in part.
    r.document.file_encoding.source_images = Some(if truncated || count == 1 { u32::MAX } else { u32::try_from(count).unwrap_or(u32::MAX) });
    if !timings.is_empty() {
        let repeat = repeat_count(bytes);
        ctl.check().map_err(|_| IoError::Cancelled)?;
        r.document.file_encoding.gif_animation = Some(Arc::new(GifAnimation { frames: timings, repeat }));
    }
    Ok(r)
}

#[derive(Debug)]
pub(super) struct Frame {
    pub delay_cs: u16,
    pub visibility: Vec<(usize, bool)>,
    /// Whole-pixel displacement from the PSD layer's saved position.
    pub positions: Vec<(usize, (i32, i32))>,
}

/// The original frame order and sparse layer states of an imported animation.
#[derive(Debug)]
pub struct FrameAnimation {
    pub(super) layers: Vec<LayerId>,
    pub(super) frames: Vec<Frame>,
    pub(super) repeat: Option<u16>,
    /// PSD layers already show this frame in the saved document. GIF frames use their layer IDs.
    pub(super) saved_frame: Option<usize>,
}

#[derive(Clone, Default)]
struct FrameLayerState {
    visible: Option<bool>,
    offset: Option<(i32, i32)>,
}

impl FrameAnimation {
    /// Frame delays in playback order, in centiseconds.
    pub fn delays(&self) -> impl ExactSizeIterator<Item = u16> + '_ {
        self.frames.iter().map(|frame| frame.delay_cs)
    }

    /// The original delay of the frame at `index`.
    pub fn delay(&self, index: usize) -> Option<u16> {
        self.frames.get(index).map(|frame| frame.delay_cs)
    }

    /// The frame selected when the animation was saved, zero-based.
    pub fn saved_frame(&self) -> Option<usize> {
        self.saved_frame
    }

    /// The pixel layer for a frame imported from a GIF.
    pub fn gif_layer(&self, index: usize) -> Option<LayerId> {
        if self.saved_frame.is_none() { self.layers.get(index).copied() } else { None }
    }

    /// Find the same GIF frame after its layer moved in the document.
    pub fn gif_frame_of(&self, layer: LayerId) -> Option<usize> {
        if self.saved_frame.is_none() { self.layers.iter().position(|&id| id == layer) } else { None }
    }

    /// Total repetitions after the first play. Zero is infinite and None plays once.
    pub fn repeat(&self) -> Option<u16> {
        self.repeat
    }

    fn frame_states(&self, index: usize, ctl: &Interrupt) -> Result<Vec<FrameLayerState>, IoError> {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        if index >= self.frames.len() {
            return Err(IoError::Unsupported("animation frame index is outside the timeline".into()));
        }
        if Some(index) == self.saved_frame {
            return Ok(Vec::new());
        }
        if let Some(visible) = self.gif_layer(index) {
            return Ok(self.layers.iter().map(|&id| FrameLayerState { visible: Some(id == visible), offset: None }).collect());
        }
        let mut changes = vec![FrameLayerState::default(); self.layers.len()];
        for frame in self.frames.iter().take(index + 1) {
            ctl.check().map_err(|_| IoError::Cancelled)?;
            for &(at, value) in &frame.visibility {
                if let Some(change) = changes.get_mut(at) {
                    change.visible = Some(value);
                }
            }
            for &(at, offset) in &frame.positions {
                if let Some(change) = changes.get_mut(at) {
                    change.offset = Some(offset);
                }
            }
        }
        Ok(changes)
    }

    /// Layer eye states that override the document when viewing this frame.
    pub fn frame_visibility(&self, index: usize) -> HashMap<LayerId, bool> {
        let states = self.frame_states(index, &Interrupt::NONE).unwrap_or_default();
        self.layers.iter().zip(states).filter_map(|(&id, state)| Some((id, state.visible?))).collect()
    }

    /// Makes a preview of one frame, sharing the document's pixels where no positioning changes.
    /// The original layered document and its retained animation metadata are left intact.
    pub fn frame_document(&self, doc: &Document, index: usize, ctl: &Interrupt) -> Result<Document, IoError> {
        let changes = self.frame_states(index, ctl)?;
        let mut view = doc.clone();
        for (&id, FrameLayerState { visible, offset }) in self.layers.iter().zip(changes) {
            ctl.check().map_err(|_| IoError::Cancelled)?;
            if visible.is_none() && offset.is_none() {
                continue;
            }
            // Edits may have deleted an original layer or replaced its content since import.
            let Some(layer) = doc.path_of(id).and_then(|path| view.layer_at_mut(&path)) else { continue };
            if let Some((dx, dy)) = offset.filter(|&offset| offset != (0, 0))
                && matches!(layer.content, LayerContent::Raster(_) | LayerContent::Text(_))
            {
                shift_frame_layer(layer, dx, dy)?;
            }
            if let Some(visible) = visible {
                layer.visible = visible;
            }
        }
        Ok(view)
    }
}

/// Reads the imported PSD frame animation if the document contains one.
pub fn read_psd_frame_animation(doc: &Document) -> Option<Result<FrameAnimation, IoError>> {
    super::psd_animation::is_present(doc).then(|| super::psd_animation::plan(doc, &Interrupt::NONE))
}

/// Reads the layer-based animation of a GIF, in current layer order.
pub fn read_gif_frame_animation(doc: &Document) -> Option<Result<FrameAnimation, IoError>> {
    doc.file_encoding.gif_animation.as_deref().map(|animation| gif_plan(doc, animation))
}

/// Whether export must evaluate retained GIF or PSD frame-animation metadata. This is a
/// cheap recognition check, not validation: damaged/unsupported animations fail on export
/// instead of quietly falling back to a misleading static image.
pub fn has_frame_animation(doc: &Document) -> bool {
    doc.file_encoding.gif_animation.is_some() || super::psd_animation::is_present(doc)
}

fn gif_plan(doc: &Document, animation: &GifAnimation) -> Result<FrameAnimation, IoError> {
    if animation.frames.is_empty() || animation.frames.len() > codecs::MAX_GIF_FRAMES {
        return Err(IoError::Unsupported("invalid GIF animation frame count".into()));
    }
    let mut delays = HashMap::with_capacity(animation.frames.len());
    for frame in &animation.frames {
        if delays.insert(frame.layer, frame.delay_cs).is_some() {
            return Err(IoError::Unsupported("GIF frame layers must be unique".into()));
        }
    }
    let layers: Vec<_> = doc.walk().into_iter().filter_map(|(_, _, layer)| delays.get(&layer.id).map(|&delay| (layer.id, delay))).collect();
    if layers.is_empty() {
        return Err(IoError::Unsupported("no GIF animation frame layers remain".into()));
    }
    let mut frames = Vec::with_capacity(layers.len());
    for (i, (_, delay_cs)) in layers.iter().enumerate() {
        let mut visibility = if i == 0 { (0..layers.len()).map(|n| (n, false)).collect() } else { vec![(i - 1, false)] };
        visibility.push((i, true));
        frames.push(Frame { delay_cs: *delay_cs, visibility, positions: Vec::new() });
    }
    Ok(FrameAnimation { layers: layers.into_iter().map(|(id, _)| id).collect(), frames, repeat: animation.repeat, saved_frame: None })
}

/// Encode known frame animation using a caller's per-frame renderer/quantizer. GIF imports
/// follow current frame-layer order; PSDs follow their explicit frame IDs and sparse layer
/// visibility and position states. Other visible layers remain overlays.
pub fn export_with(
    doc: &Document,
    size: Size,
    ctl: &Interrupt,
    each: &mut dyn FnMut(&Document, u16) -> Result<GifFrame, IoError>,
) -> Result<ExportResult, IoError> {
    ctl.check().map_err(|_| IoError::Cancelled)?;
    if size.width == 0 || size.height == 0 || size.width > 65535 || size.height > 65535 {
        return Err(IoError::Unsupported("GIF size must be 1..=65535 pixels per side".into()));
    }
    let plan = match &doc.file_encoding.gif_animation {
        Some(animation) => gif_plan(doc, animation)?,
        None => super::psd_animation::plan(doc, ctl)?,
    };
    let paths: Vec<_> =
        plan.layers.iter().map(|id| doc.path_of(*id).ok_or_else(|| IoError::Unsupported("an animation layer is missing".into()))).collect::<Result<_, _>>()?;
    // All indexed frames remain live for final encoding; floating-point compositing and
    // quantization need several full-canvas buffers. Check both before any frame renders.
    let pixels = u64::from(size.width).saturating_mul(u64::from(size.height));
    let work = u64::from(doc.size.width).saturating_mul(u64::from(doc.size.height)).saturating_mul(128);
    let staged = pixels.saturating_add(1024).saturating_mul(plan.frames.len() as u64);
    let budget = crate::memory::resolve_budget(crate::memory::MemorySnapshot::current(), None).soft_limit.min(2 << 30);
    if work.saturating_add(staged) > budget {
        return Err(IoError::Unsupported("the GIF frames and quantization workspace exceed the available export memory budget".into()));
    }
    // One shared-tile view is reused; do not clone the whole stack once per frame.
    let mut view = doc.clone();
    let mut frames = Vec::with_capacity(plan.frames.len());
    for (i, frame) in plan.frames.iter().enumerate() {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        for &(index, (dx, dy)) in &frame.positions {
            ctl.check().map_err(|_| IoError::Cancelled)?;
            let path = paths.get(index).ok_or_else(|| IoError::Unsupported("an animation layer reference is invalid".into()))?;
            let source = doc.layer_at(path).ok_or_else(|| IoError::Unsupported("an animation layer is missing".into()))?;
            let layer = view.layer_at_mut(path).ok_or_else(|| IoError::Unsupported("an animation layer is missing".into()))?;
            let mut moved = source.clone();
            moved.visible = layer.visible;
            if (dx, dy) != (0, 0) {
                shift_frame_layer(&mut moved, dx, dy)?;
            }
            *layer = moved;
        }
        for &(index, visible) in &frame.visibility {
            let path = paths.get(index).ok_or_else(|| IoError::Unsupported("an animation layer reference is invalid".into()))?;
            let layer = view.layer_at_mut(path).ok_or_else(|| IoError::Unsupported("an animation layer is missing".into()))?;
            layer.visible = visible;
        }
        frames.push(each(&view, frame.delay_cs)?);
        ctl.check().map_err(|_| IoError::Cancelled)?;
        ctl.progress(0.95 * (i + 1) as f32 / plan.frames.len() as f32);
    }
    let bytes = encode(size, &frames, plan.repeat, ctl)?;
    ctl.check().map_err(|_| IoError::Cancelled)?;
    ctl.progress(1.0);
    Ok(ExportResult { bytes, warnings: Vec::new() })
}

fn shift_frame_layer(layer: &mut Layer, dx: i32, dy: i32) -> Result<(), IoError> {
    let shift = |surface: &mut Surface| -> Result<(), IoError> {
        let bounds = photocraft_compose::bounds::content_bounds(surface);
        let shifted = bounds.translate(dx, dy);
        if shifted.width() != bounds.width() || shifted.height() != bounds.height() {
            return Err(IoError::Unsupported("a moved GIF frame layer exceeds the coordinate range".into()));
        }
        *surface = surface.translated(dx, dy, bounds);
        Ok(())
    };
    let transform = Affine::translate(f64::from(dx), f64::from(dy));
    match &mut layer.content {
        LayerContent::Raster(surface) => shift(surface)?,
        LayerContent::Text(text) => {
            text.transform = transform.mul(&text.transform);
            // The cached glyph pixels retain Photoshop's appearance and stay editable in
            // the source. Re-laying out the text for each frame would depend on local fonts.
            if let Some(cache) = &mut text.cache {
                shift(cache)?;
            }
        }
        _ => return Err(IoError::Unsupported("GIF frame offset needs a pixel or type layer".into())),
    }
    if let Some(mask) = layer.mask.as_mut().filter(|mask| mask.linked) {
        shift(&mut mask.surface)?;
    }
    if let Some(mask) = layer.vector_mask.as_mut().filter(|mask| mask.linked) {
        mask.path = mask.path.transform(&transform);
    }
    if let Some((x, y)) = &mut layer.effects.reference {
        *x += f64::from(dx);
        *y += f64::from(dy);
    }
    Ok(())
}

pub(super) fn export(doc: &Document, opts: &ExportOptions, ctl: &Interrupt) -> Result<ExportResult, IoError> {
    use photocraft_algo::quantize::{self, Dither, Forced, PaletteKind};
    let mut warnings = Vec::new();
    let mut result = export_with(doc, doc.size, ctl, &mut |frame, delay_cs| {
        // The outer frame loop owns progress; compositing still uses the same cancellation.
        let cancel = || ctl.cancelled();
        let frame_ctl = Interrupt::cancel_only(&cancel);
        let img = document_to_image_for_with_renderer(frame, &mut warnings, false, false, &frame_ctl, None)?;
        let mut img = prepare_flat(img, Format::Gif, &mut warnings)?;
        strip_xmp(&mut img.meta, opts);
        let img = img.convert(ChannelLayout::Rgba, CSample::U8);
        let (pixels, _) = img.data().as_chunks::<4>();
        let mut px: Vec<[f32; 4]> = pixels.iter().map(|pixel| pixel.map(|value| f32::from(value) / 255.0)).collect();
        let transparent = px.iter().any(|p| p[3] < 0.5);
        let visible: Vec<_> = px.iter().filter(|p| p[3] >= 0.5).map(|p| [p[0], p[1], p[2], 1.0]).collect();
        let src = if visible.is_empty() { &px } else { &visible };
        let mut palette =
            quantize::build_palette(src, PaletteKind::Adaptive, if transparent { 255 } else { 256 }, Forced::None).map_err(IoError::Unsupported)?;
        let index = transparent.then(|| {
            palette.truncate(255);
            palette.push([0, 0, 0]);
            palette.len() - 1
        });
        let indices = quantize::quantize(&mut px, img.width() as usize, &palette, Dither::None, 1.0, index);
        Ok(GifFrame { indices, palette, transparent: index.map(|i| i as u8), delay_cs })
    })?;
    for warning in warnings {
        if !result.warnings.contains(&warning) {
            result.warnings.push(warning);
        }
    }
    Ok(result)
}

pub(super) fn repeat_count(bytes: &[u8]) -> Option<u16> {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut decoder = options.read_info(bytes).ok()?;
    // The extension can appear after the first image, so walk metadata until it is found.
    while decoder.repeat() == gif::Repeat::Finite(0) && decoder.next_frame_info().ok()?.is_some() {}
    match decoder.repeat() {
        gif::Repeat::Infinite => Some(0),
        gif::Repeat::Finite(n) => Some(n).filter(|&n| n > 0),
    }
}

fn encode(size: Size, frames: &[GifFrame], repeat: Option<u16>, ctl: &Interrupt) -> Result<Vec<u8>, IoError> {
    let animated_error = |error: gif::EncodingError| IoError::Unsupported(format!("GIF animation could not be written: {error}"));
    let (width, height) = (size.width as u16, size.height as u16);
    let mut encoder = gif::Encoder::new(Vec::new(), width, height, &[]).map_err(animated_error)?;
    if let Some(count) = repeat {
        encoder.set_repeat(if count == 0 { gif::Repeat::Infinite } else { gif::Repeat::Finite(count) }).map_err(animated_error)?;
    }
    for frame in frames {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        if frame.indices.len() != usize::from(width) * usize::from(height)
            || frame.palette.is_empty()
            || frame.palette.len() > 256
            || frame.indices.iter().any(|&index| usize::from(index) >= frame.palette.len())
            || frame.transparent.is_some_and(|index| usize::from(index) >= frame.palette.len())
        {
            return Err(IoError::Unsupported("invalid GIF frame palette or pixels".into()));
        }
        // Each frame is a full picture. Clear even an opaque frame so the next one's transparent
        // pixels do not show the previous frame through them.
        let frame = gif::Frame {
            width,
            height,
            delay: frame.delay_cs,
            dispose: gif::DisposalMethod::Background,
            transparent: frame.transparent,
            palette: Some(frame.palette.iter().flatten().copied().collect()),
            buffer: Cow::Borrowed(&frame.indices),
            ..Default::default()
        };
        encoder.write_frame(&frame).map_err(animated_error)?;
    }
    encoder.into_inner().map_err(animated_error)
}
