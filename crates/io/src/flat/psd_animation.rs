//! Evaluate legacy PSD frame-animation visibility and position without rewriting retained metadata.
//! Sparse states carry forward in explicit playback order; layer IDs are PSD IDs, not indices.
//! Animated effects, opacity and text content need a fuller timeline model.

use super::gif_animation::{Frame, FrameAnimation};
use super::{Document, Interrupt, IoError, codecs};
use craft_psd::animation::{self, AnimationResource};
use craft_psd::descriptor::{Descriptor, Value};
use photocraft_doc::{Layer, LayerContent};
use std::collections::{HashMap, HashSet};

// Descriptor decoding and the sparse plan must be bounded independently of the GIF pixels.
const MAX_METADATA_BYTES: usize = 64 << 20;
const MAX_STATE_REFERENCES: usize = 1_000_000;

fn error(message: &str) -> IoError {
    IoError::Unsupported(format!("PSD frame animation: {message}"))
}

fn resources(doc: &Document) -> impl Iterator<Item = &[u8]> {
    doc.metadata.psd_resources.iter().filter(|(id, _, bytes)| (4000..=4999).contains(id) && bytes.starts_with(b"mani")).map(|(_, _, bytes)| bytes.as_slice())
}

pub(super) fn is_present(doc: &Document) -> bool {
    resources(doc).next().is_some()
}

fn integer(d: &Descriptor, key: &str) -> Result<Option<i32>, IoError> {
    match d.get(key) {
        None => Ok(None),
        Some(Value::Integer(v)) => Ok(Some(*v)),
        _ => Err(error("a frame setting has the wrong integer type")),
    }
}

fn envelope(data: &[u8]) -> Result<AnimationResource<'_>, IoError> {
    if data.len() > MAX_METADATA_BYTES {
        return Err(error("animation metadata exceeds the export limit"));
    }
    let bytes: [u8; 4] = data.get(8..12).and_then(|b| b.try_into().ok()).ok_or_else(|| error("truncated animation envelope"))?;
    let end = usize::try_from(u32::from_be_bytes(bytes)).ok().and_then(|n| n.checked_add(12)).ok_or_else(|| error("invalid animation length"))?;
    let body = data.get(..end).ok_or_else(|| error("truncated animation envelope"))?;
    // The resource can contain opaque data after the declared IRFR records. Real PSDs
    // have different trailer lengths. Keep the original resource bytes for layered saves.
    Ok(AnimationResource::from_bytes(body)?)
}

fn position(state: &Descriptor) -> Result<Option<(i32, i32)>, IoError> {
    match state.get("Ofst") {
        None => Ok(None),
        Some(Value::Descriptor(offset)) => {
            let x = integer(offset, "Hrzn")?.ok_or_else(|| error("missing horizontal frame offset"))?;
            let y = integer(offset, "Vrtc")?.ok_or_else(|| error("missing vertical frame offset"))?;
            Ok(Some((x, y)))
        }
        _ => Err(error("invalid layer frame offset")),
    }
}

fn add_positions(frames: &mut [Frame], layer: &Layer, index: usize, active: usize, mut offsets: Vec<(usize, (i32, i32))>) -> Result<(), IoError> {
    offsets.sort_unstable_by_key(|(frame, _)| *frame);
    if offsets.first().is_some_and(|(frame, _)| *frame != 0) {
        // Photoshop omits the initial offset when it is zero. Later omissions inherit
        // the most recent position, including on frames with no layer state at all.
        offsets.insert(0, (0, (0, 0)));
    }
    let saved = offsets.iter().take_while(|(frame, _)| *frame <= active).last().map_or((0, 0), |(_, offset)| *offset);
    let mut previous = saved;
    for (frame, offset) in offsets {
        if offset == previous {
            continue;
        }
        if !matches!(layer.content, LayerContent::Raster(_) | LayerContent::Text(_)) {
            return Err(error("position animation on this layer type is not supported for GIF export yet"));
        }
        // The imported layer pixels already sit at the saved active frame's position.
        let dx = offset.0.checked_sub(saved.0).ok_or_else(|| error("horizontal frame offset is outside the coordinate range"))?;
        let dy = offset.1.checked_sub(saved.1).ok_or_else(|| error("vertical frame offset is outside the coordinate range"))?;
        let frame = frames.get_mut(frame).ok_or_else(|| error("invalid frame index"))?;
        frame.positions.push((index, (dx, dy)));
        previous = offset;
    }
    Ok(())
}

pub(super) fn plan(doc: &Document, ctl: &Interrupt) -> Result<FrameAnimation, IoError> {
    let mut candidates = resources(doc);
    let raw = candidates.next().ok_or_else(|| error("no frame-animation resource"))?;
    if candidates.next().is_some() {
        return Err(error("multiple animation resources are ambiguous"));
    }
    let resource = envelope(raw)?;
    let mut records = resource.records.iter().filter(|r| r.key == *b"AnDs");
    let record = records.next().ok_or_else(|| error("the animation has no frame descriptor"))?;
    if records.next().is_some() {
        return Err(error("multiple animation descriptors are ambiguous"));
    }
    let descriptor = animation::parse_descriptor(record.data)?.descriptor;
    let definitions = animation::frame_info(&descriptor)?;
    let sets = animation::frame_sets(&descriptor)?;
    if definitions.is_empty() || definitions.len() > codecs::MAX_GIF_FRAMES {
        return Err(error("invalid number of animation frames"));
    }
    let active_set = integer(&descriptor, "AFSt")?;
    let mut matching = sets.iter().filter(|s| active_set.map_or(sets.len() == 1, |id| s.id == id));
    let set = matching.next().ok_or_else(|| error("the active frame set is missing"))?;
    if matching.next().is_some() || set.frame_ids.is_empty() || set.frame_ids.len() > codecs::MAX_GIF_FRAMES {
        return Err(error("invalid or ambiguous frame set"));
    }
    let active = usize::try_from(set.active_frame.unwrap_or(0)).map_err(|_| error("invalid active frame index"))?;
    if active >= set.frame_ids.len() {
        return Err(error("active frame is outside the frame set"));
    }
    let mut delays = HashMap::new();
    for info in definitions {
        // An omitted PSD delay means no delay, not a fabricated 100 ms playback rate.
        let delay = u16::try_from(info.delay_centiseconds.unwrap_or(0)).map_err(|_| error("frame delay exceeds GIF's 65535-centisecond limit"))?;
        if delays.insert(info.id, delay).is_some() {
            return Err(error("duplicate frame definition"));
        }
    }
    let mut indices = HashMap::new();
    let mut frames = Vec::with_capacity(set.frame_ids.len());
    for (index, id) in set.frame_ids.iter().enumerate() {
        if indices.insert(*id, index).is_some() {
            return Err(error("duplicate frame in playback order"));
        }
        let delay_cs = *delays.get(id).ok_or_else(|| error("playback references an unknown frame"))?;
        frames.push(Frame { delay_cs, visibility: Vec::new(), positions: Vec::new() });
    }
    // Photoshop's loop count is total plays: zero means forever, one means play once.
    let repeat = match integer(set.descriptor, "LCnt")?.unwrap_or(1) {
        0 => Some(0),
        1 => None,
        n => Some(u16::try_from(n.checked_sub(1).ok_or_else(|| error("invalid loop count"))?).map_err(|_| error("loop count is outside GIF's range"))?),
    };
    let mut layers = Vec::new();
    let mut psd_ids = HashSet::new();
    let mut bytes_seen = raw.len();
    let mut references = 0usize;
    let mut path_components = 0usize;
    for (path, _, layer) in doc.walk() {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        // Duplicated layers intentionally lose their PSD identity. Their copied opaque mlst
        // block must not override the source layer's animation; they stay ordinary overlays.
        let Some(psd_id) = layer.psd_id else { continue };
        if !psd_ids.insert(psd_id) {
            return Err(error("duplicate PSD layer identity"));
        }
        let mut found_states = false;
        for (key, raw) in &layer.psd_blocks {
            if key != b"shmd" {
                continue;
            }
            bytes_seen = bytes_seen.saturating_add(raw.len());
            if bytes_seen > MAX_METADATA_BYTES {
                return Err(error("layer animation metadata exceeds the export limit"));
            }
            for item in craft_psd::metadata::parse_shmd(raw)? {
                if item.key != *b"mlst" {
                    continue;
                }
                if found_states {
                    return Err(error("multiple state lists for one layer"));
                }
                found_states = true;
                let descriptor = item.animation_descriptor().ok_or_else(|| error("missing layer descriptor"))??;
                let states = animation::layer_frame_states(&descriptor.descriptor)?;
                if u32::from_ne_bytes(states.layer_id.to_ne_bytes()) != psd_id {
                    return Err(error("layer states reference the wrong PSD layer"));
                }
                let index = layers.len();
                // Other state is supported only when constant. Keep the current
                // editable pixels/text/effects instead of reapplying stale imported values.
                let mut constants = HashMap::new();
                let mut assigned = HashSet::new();
                let mut offsets = Vec::new();
                let mut first_visibility = false;
                let mut changed_before_active = false;
                for state in states.states {
                    ctl.check().map_err(|_| IoError::Cancelled)?;
                    references = references.saturating_add(state.frame_ids.len());
                    if references > MAX_STATE_REFERENCES {
                        return Err(error("too many layer/frame state references"));
                    }
                    if state.frame_ids.is_empty() {
                        return Err(error("a layer state has no frame references"));
                    }
                    if state.frame_ids.iter().any(|id| indices.contains_key(id)) {
                        let includes_first = state.frame_ids.iter().any(|id| indices.get(id) == Some(&0));
                        for (key, value) in &state.descriptor.items {
                            if key.is("FrLs") || key.is("enab") || key.is("Ofst") {
                                continue;
                            }
                            let entry = constants.entry(key.clone()).or_insert((value, false));
                            if entry.0 != value {
                                return Err(error("animated opacity, styles or text are not supported for GIF export yet"));
                            }
                            entry.1 |= includes_first;
                        }
                    }
                    let visible = match state.descriptor.get("enab") {
                        None => None,
                        Some(Value::Boolean(v)) => Some(*v),
                        _ => return Err(error("layer visibility must be boolean")),
                    };
                    let offset = position(state.descriptor)?;
                    for id in state.frame_ids {
                        if !delays.contains_key(&id) {
                            return Err(error("layer state references an unknown frame"));
                        }
                        let Some(&frame_index) = indices.get(&id) else { continue };
                        if !assigned.insert(frame_index) {
                            return Err(error("overlapping layer states for a frame"));
                        }
                        if let Some(visible) = visible {
                            first_visibility |= frame_index == 0;
                            changed_before_active |= frame_index > 0 && frame_index <= active;
                            let frame = frames.get_mut(frame_index).ok_or_else(|| error("invalid frame index"))?;
                            frame.visibility.push((index, visible));
                        }
                        if let Some(offset) = offset {
                            offsets.push((frame_index, offset));
                        }
                    }
                }
                if constants.values().any(|(_, includes_first)| !includes_first) {
                    return Err(error("an opacity, style or text change starts after the first frame; this animation is not supported yet"));
                }
                if !first_visibility && changed_before_active {
                    return Err(error("the first visibility is missing and the saved active frame is later; save the PSD on its first animation frame"));
                }
                add_positions(&mut frames, layer, index, active, offsets)?;
            }
        }
        if found_states {
            path_components = path_components.saturating_add(path.len());
            if path_components > MAX_STATE_REFERENCES {
                return Err(error("animation layer paths exceed the export limit"));
            }
            layers.push(layer.id);
        }
    }
    if layers.is_empty() {
        return Err(error("no retained layer animation states remain"));
    }
    Ok(FrameAnimation { layers, frames, repeat, saved_frame: Some(active) })
}
