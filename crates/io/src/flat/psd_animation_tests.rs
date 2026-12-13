//! Synthetic PSD animation tests; no private artwork or Photoshop code is embedded.
use super::*;
use craft_psd::animation::{AnimationRecord, AnimationResource};
use craft_psd::descriptor::{Descriptor, Value, VersionedDescriptor};
use craft_psd::metadata::{MetadataItem, write_shmd};

fn list(ids: &[i32]) -> Value {
    Value::List(ids.iter().copied().map(Value::Integer).collect())
}

fn state(id: i32, visible: Option<bool>) -> Descriptor {
    let d = Descriptor::default().with("FrLs", list(&[id]));
    match visible {
        Some(v) => d.with("enab", Value::Boolean(v)),
        None => d,
    }
}

fn states(layer: &mut Layer, values: Vec<Descriptor>) {
    let d = Descriptor::default()
        .with("LaID", Value::Integer(layer.psd_id.unwrap() as i32))
        .with("LaSt", Value::List(values.into_iter().map(Value::Descriptor).collect()));
    layer.psd_blocks = vec![(*b"shmd", Arc::new(write_shmd(&[MetadataItem::new(*b"mlst", VersionedDescriptor::new(d).to_bytes())])))];
}

fn resource(doc: &mut Document, order: &[i32], repeat: i32, active: i32, trailer: &[u8]) {
    let frames = [(902, 12), (701, 3), (305, 7)]
        .into_iter()
        .map(|(id, delay)| Value::Descriptor(Descriptor::default().with("FrID", Value::Integer(id)).with("FrDl", Value::Integer(delay))))
        .collect();
    let set = Descriptor::default()
        .with("FsID", Value::Integer(8))
        .with("AFrm", Value::Integer(active))
        .with("FsFr", list(order))
        .with("LCnt", Value::Integer(repeat));
    let descriptor =
        Descriptor::default().with("AFSt", Value::Integer(8)).with("FrIn", Value::List(frames)).with("FSts", Value::List(vec![Value::Descriptor(set)]));
    let bytes = VersionedDescriptor::new(descriptor).to_bytes();
    let mut raw = AnimationResource { records: vec![AnimationRecord { key: *b"AnDs", data: &bytes }] }.to_bytes().unwrap();
    raw.extend_from_slice(trailer);
    doc.metadata.psd_resources = vec![(4000, String::new(), Arc::new(raw))];
}

fn document() -> Document {
    let mut doc = Document::new("synthetic animation", Size::new(3, 1), ColorMode::Rgb, SampleType::U8);
    for (id, color, visible) in [(12, [0., 0., 1., 1.], false), (11, [1., 0., 0., 1.], true), (13, [0., 1., 0., 1.], false)] {
        let mut layer = Layer::raster("frame", doc.pixel_format());
        layer.psd_id = Some(id);
        layer.visible = visible;
        layer.surface_mut().unwrap().fill_rect(doc.bounds(), &color);
        doc.layers.push(layer);
    }
    // State list order, definition order, layer order and playback order deliberately differ.
    states(&mut doc.layers[0], vec![state(902, Some(false)), state(701, Some(false)), state(305, Some(true))]);
    states(&mut doc.layers[1], vec![state(902, None), state(701, None), state(305, Some(false))]);
    states(&mut doc.layers[2], vec![state(902, Some(true)), state(701, Some(false)), state(305, None)]);
    let mut overlay = Layer::raster("constant overlay", doc.pixel_format());
    overlay.psd_id = Some(14);
    overlay.surface_mut().unwrap().fill_rect(Rect::new(1, 0, 2, 1), &[1.; 4]);
    // An initial constant non-visibility setting must not be mistaken for an animated track.
    states(&mut overlay, vec![state(701, Some(true)).with("Opct", Value::Integer(100)), state(305, None), state(902, None)]);
    doc.layers.push(overlay);
    resource(&mut doc, &[701, 305, 902], 0, 0, &[0; 4]);
    doc
}

fn assert_frames(doc: &Document) {
    let before = doc.clone();
    let bytes = crate::export(doc, "gif", &Default::default()).unwrap().bytes;
    let frames = codecs::decode_gif_frames(&bytes, &Default::default()).unwrap();
    assert_eq!(frames.len(), 3, "PSD frame-animation metadata must drive GIF output");
    for (frame, (color, delay)) in frames.iter().zip([([255, 0, 0, 255], 30), ([0, 0, 255, 255], 70), ([0, 255, 0, 255], 120)]) {
        assert_eq!(frame.delay_ms, delay);
        assert_eq!(frame.image.to_rgba8(), [color, [255; 4], color].concat());
    }
    assert_eq!(loop_count(&bytes), Some(0));
    assert_eq!(doc, &before, "export must preserve the editable source document");
}

#[test]
fn psd_animation_export_uses_explicit_order_sparse_states_and_overlays() {
    let doc = document();
    let psd = crate::export(&doc, "psd", &Default::default()).unwrap().bytes;
    let imported = crate::import("synthetic.psd", &psd).unwrap().document;
    assert_frames(&imported);
}

#[test]
fn imported_psd_frame_previews_follow_source_timing_and_layer_states() {
    let psd = crate::export(&document(), "psd", &Default::default()).unwrap().bytes;
    let doc = crate::import("preview.psd", &psd).unwrap().document;
    let before = doc.clone();
    let animation = crate::read_psd_frame_animation(&doc).unwrap().unwrap();
    assert_eq!(animation.delays().collect::<Vec<_>>(), [3, 7, 12]);
    assert_eq!(animation.saved_frame(), Some(0));
    assert_eq!(animation.repeat(), Some(0));
    for index in [2, 0, 1, 2] {
        let expected = [[255, 0, 0, 255], [0, 0, 255, 255], [0, 255, 0, 255]][index];
        let frame = animation.frame_document(&doc, index, &Interrupt::NONE).unwrap();
        let image = photocraft_compose::render(&frame, frame.bounds()).to_rgba8();
        assert_eq!(image.pixels, [expected, [255; 4], expected].concat());
    }
    assert!(animation.frame_document(&doc, 3, &Interrupt::NONE).is_err());
    assert_eq!(doc, before);
}

#[test]
fn psd_animation_exports_the_declared_records_and_preserves_opaque_trailers() {
    for tail in [&[0xcc, 0xcc, 0xcc, 0][..], &[0xa5; 52][..]] {
        let mut doc = document();
        resource(&mut doc, &[701, 305, 902], 0, 0, tail);
        let psd = crate::export(&doc, "psd", &Default::default()).unwrap().bytes;
        let imported = crate::import("synthetic-trailer.psd", &psd).unwrap().document;
        assert!(imported.metadata.psd_resources.contains(&doc.metadata.psd_resources[0]));
        assert_frames(&imported);
    }
}

fn at(state: Descriptor, x: i32, y: i32) -> Descriptor {
    state.with("Ofst", Value::Descriptor(Descriptor::default().with("Hrzn", Value::Integer(x)).with("Vrtc", Value::Integer(y))))
}

#[test]
fn psd_animation_moves_cached_type_from_the_saved_active_frame_and_carries_omitted_offsets() {
    for (active, saved_x) in [(0, 0), (1, 2)] {
        let mut doc = Document::new("position animation", Size::new(3, 1), ColorMode::Rgb, SampleType::U8);
        let mut cache = Surface::new(doc.pixel_format());
        cache.fill_rect(Rect::new(saved_x, 0, saved_x + 1, 1), &[1., 0., 0., 1.]);
        let text = photocraft_doc::TextLayer { text: "Demo".into(), cache: Some(cache), ..Default::default() };
        let mut layer = Layer::new("moving type", LayerContent::Text(text));
        layer.psd_id = Some(12);
        states(&mut layer, vec![at(state(305, None), 2, 0), state(902, None), state(701, Some(true))]);
        doc.layers.push(layer);
        resource(&mut doc, &[701, 305, 902], 0, active, &[0xa5; 52]);

        let before = doc.clone();
        let bytes = crate::export(&doc, "gif", &Default::default()).unwrap().bytes;
        let frames = codecs::decode_gif_frames(&bytes, &Default::default()).unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, pixel) in frames.iter().zip([0, 2, 2]) {
            let pixels = frame.image.to_rgba8();
            let alpha: Vec<_> = pixels.iter().skip(3).step_by(4).copied().collect();
            assert_eq!(pixels[pixel * 4..pixel * 4 + 4], [255, 0, 0, 255]);
            assert_eq!(alpha.iter().filter(|&&value| value != 0).count(), 1);
        }
        assert_eq!(doc, before);
    }
}

#[test]
fn psd_animation_survives_native_save_and_layer_id_remapping() {
    let doc = document();
    let saved = photocraft_format::save_to_bytes(&doc, &Default::default()).unwrap();
    let mut loaded = photocraft_format::load_from_bytes(&saved).unwrap();
    for layer in &mut loaded.layers {
        layer.id = photocraft_doc::LayerId::fresh();
    }
    assert_frames(&loaded);
}

#[test]
fn psd_animation_without_envelope_trailer_is_supported_too() {
    let mut doc = document();
    resource(&mut doc, &[701, 305, 902], 0, 0, &[]);
    assert_frames(&doc);
}

#[test]
fn static_psd_layers_do_not_become_animation() {
    let mut doc = document();
    doc.metadata.psd_resources.clear();
    let psd = crate::export(&doc, "psd", &Default::default()).unwrap().bytes;
    let imported = crate::import("still.psd", &psd).unwrap().document;
    let bytes = crate::export(&imported, "gif", &Default::default()).unwrap().bytes;
    assert_eq!(codecs::decode_gif_frames(&bytes, &Default::default()).unwrap().len(), 1);
}

#[test]
fn psd_animation_rejects_invalid_frame_references_and_truncated_records() {
    for order in [vec![701, 701], vec![701, 999], vec![]] {
        let mut doc = document();
        resource(&mut doc, &order, 0, 0, &[]);
        assert!(crate::export(&doc, "gif", &Default::default()).is_err(), "{order:?}");
    }
    let mut doc = document();
    let data = Arc::make_mut(&mut doc.metadata.psd_resources[0].2);
    data.truncate(data.len() - 5); // Four trailer bytes and one declared record byte.
    assert!(crate::export(&doc, "gif", &Default::default()).is_err());
}

#[test]
fn psd_animation_rejects_malformed_and_out_of_range_positions() {
    let mut doc = document();
    let wrong_type = state(305, None).with("Ofst", Value::Integer(1));
    states(&mut doc.layers[3], vec![state(701, Some(true)), wrong_type, state(902, None)]);
    assert!(crate::export(&doc, "gif", &Default::default()).is_err());

    for (first, second) in [(i32::MIN, i32::MAX), (i32::MAX, i32::MIN)] {
        states(&mut doc.layers[3], vec![at(state(701, Some(true)), first, 0), at(state(305, None), second, 0), state(902, None)]);
        assert!(crate::export(&doc, "gif", &Default::default()).is_err());
    }
}

#[test]
fn psd_animation_rejects_unsupported_animated_properties_and_wrong_visibility_type() {
    for changed in [Value::Integer(50), Value::Boolean(false)] {
        let mut doc = document();
        let key = if matches!(&changed, Value::Integer(_)) { "Opct" } else { "enab" };
        let first = state(701, Some(true)).with("Opct", Value::Integer(100));
        let second = state(305, None).with(key, if key == "enab" { Value::Integer(1) } else { changed });
        states(&mut doc.layers[3], vec![first, second, state(902, None)]);
        assert!(crate::export(&doc, "gif", &Default::default()).is_err());
    }
    let mut doc = document();
    states(&mut doc.layers[3], vec![state(701, Some(true)), state(305, None).with("Opct", Value::Integer(50)), state(902, None)]);
    assert!(crate::export(&doc, "gif", &Default::default()).is_err(), "a property introduced after frame one is not constant");
}

#[test]
fn psd_animation_retains_finite_and_once_loop_settings() {
    for (stored, gif) in [(0, Some(0)), (1, None), (4, Some(3))] {
        let mut doc = document();
        resource(&mut doc, &[701, 305, 902], stored, 0, &[]);
        let bytes = crate::export(&doc, "gif", &Default::default()).unwrap().bytes;
        assert_eq!(loop_count(&bytes), gif, "PSD LCnt counts total plays; GIF counts repeats");
    }
}

#[test]
fn psd_animation_honours_cancellation_and_does_not_guess_nonfirst_saved_baseline() {
    let mut doc = document();
    let ctl = Interrupt::cancel_only(&|| true);
    assert!(matches!(super::export_flat_with(&doc, Format::Gif, &Default::default(), &ctl), Err(IoError::Cancelled)));
    resource(&mut doc, &[701, 305, 902], 0, 1, &[]);
    // The first red visibility is omitted. A later saved active frame cannot supply that
    // baseline after a visibility change; reject rather than invent the first frame.
    assert!(crate::export(&doc, "gif", &Default::default()).is_err());
}

#[test]
fn psd_animation_ignores_copied_metadata_without_psd_identity() {
    let mut doc = document();
    let mut duplicate = doc.layers[0].clone();
    duplicate.id = photocraft_doc::LayerId::fresh();
    duplicate.psd_id = None;
    duplicate.visible = false;
    doc.layers.push(duplicate);
    assert_frames(&doc);
    doc.layers[0].psd_id = Some(11);
    assert!(crate::export(&doc, "gif", &Default::default()).is_err(), "ambiguous original PSD identities must fail");
}

#[test]
fn psd_animation_checks_memory_before_render_and_cancels_between_frames() {
    let doc = document();
    let mut count = 0;
    let snapshot = crate::memory::MemorySnapshot { available_ram: Some(0), swap_free: Some(0), commit_headroom: Some(0) };
    crate::memory::with_mock_memory(snapshot, || {
        assert!(
            crate::export_gif_animation_with(&doc, doc.size, &Interrupt::NONE, &mut |_, _| {
                count += 1;
                Err(IoError::Unsupported("renderer should not be called".into()))
            })
            .is_err()
        );
    });
    assert_eq!(count, 0);
    use std::sync::atomic::{AtomicBool, Ordering};
    let cancelled = AtomicBool::new(false);
    let cancel = || cancelled.load(Ordering::Relaxed);
    let ctl = Interrupt::cancel_only(&cancel);
    let result = crate::export_gif_animation_with(&doc, doc.size, &ctl, &mut |_, delay_cs| {
        count += 1;
        cancelled.store(true, Ordering::Relaxed);
        Ok(codecs::web::GifFrame { indices: vec![0; 3], palette: vec![[0; 3]], transparent: None, delay_cs })
    });
    assert!(matches!(result, Err(IoError::Cancelled)));
    assert_eq!(count, 1);
}

fn loop_count(bytes: &[u8]) -> Option<u16> {
    super::gif_animation::repeat_count(bytes)
}
