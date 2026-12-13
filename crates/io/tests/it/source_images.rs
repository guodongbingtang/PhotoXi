//! `FileEncoding::source_images`: a file holding more images than the one a document opens from
//! (an animation, a multi-size icon) is recorded so File › Save doesn't write over it (#5733).

use crate::common::raster;
use photocraft_codecs::web::{GifFrame, encode_gif_animated};
use photocraft_doc::Layer;
use photocraft_format::{LoadOptions, load_from_bytes_with, save_to_bytes};
use photocraft_io::import;

/// A 3×2 animated GIF of `frames` identical frames.
fn gif(frames: usize) -> Vec<u8> {
    let frames: Vec<GifFrame> = (0..frames).map(|_| GifFrame { indices: vec![0; 6], palette: vec![[255, 0, 0]], transparent: None, delay_cs: 5 }).collect();
    encode_gif_animated(3, 2, &frames, true).unwrap()
}

/// An icon file whose `entries` directory entries all point at one PNG image.
fn ico(entries: u16) -> Vec<u8> {
    let mut d = photocraft_doc::Document::new("i", photocraft_geom::Size::new(4, 4), photocraft_color::ColorMode::Rgb, photocraft_color::SampleType::U8);
    let fmt = d.pixel_format();
    d.layers.push(raster("Layer 0", fmt, d.bounds(), 3, true));
    let one = photocraft_io::export(&d, "i.ico", &Default::default()).unwrap().bytes;
    // ICONDIR (6 bytes) + one 16-byte ICONDIRENTRY whose last 4 bytes are the image offset.
    let (entry, image) = (&one[6..22], &one[22..]);
    let offset = 6 + 16 * u32::from(entries);
    let mut out = vec![0, 0, 1, 0];
    out.extend(entries.to_le_bytes());
    for _ in 0..entries {
        out.extend(&entry[..12]);
        out.extend(offset.to_le_bytes());
    }
    out.extend(image);
    out
}

/// An animated GIF records how many frames it holds; a single frame records nothing.
#[test]
fn an_animation_records_its_frame_count() {
    let animated = import("a.gif", &gif(2)).unwrap().document;
    assert_eq!(animated.file_encoding.source_images, Some(2));
    assert_eq!(animated.layers.len(), 2);
    assert!(animated.layers[0].visible);
    assert!(!animated.layers[1].visible);
    let still = import("a.gif", &gif(1)).unwrap().document;
    assert_eq!(still.file_encoding.source_images, None);
    assert_eq!(still.layers.len(), 1);
    assert_eq!(still.mode, photocraft_color::ColorMode::Indexed);
    assert!(!photocraft_io::has_frame_animation(&still));
}

#[test]
fn gif_export_uses_edited_reordered_frames_after_native_save() {
    let frames = [
        GifFrame { indices: vec![0, 1, 1], palette: vec![[255, 0, 0], [0; 3]], transparent: Some(1), delay_cs: 7 },
        GifFrame { indices: vec![0; 3], palette: vec![[0, 0, 255]], transparent: None, delay_cs: 12 },
    ];
    let mut bytes = encode_gif_animated(3, 1, &frames, true).unwrap();
    // An independently encoded finite-repeat file.
    assert_eq!(&bytes[13..29], b"\x21\xff\x0bNETSCAPE2.0\x03\x01");
    bytes[29..31].copy_from_slice(&3u16.to_le_bytes());

    let mut doc = import("a.gif", &bytes).unwrap().document;
    let edited = doc.layers[0].id;
    doc.layers[0].surface_mut().unwrap().write_pixel(0, 0, &[0.0, 1.0, 0.0, 1.0]);
    doc.layers.swap(0, 1);
    let mut overlay = Layer::raster("Overlay", doc.pixel_format());
    overlay.surface_mut().unwrap().write_pixel(1, 0, &[1.0; 4]);
    doc.layers.push(overlay);
    // A successful Save As clears source-overwrite protection but not the editable animation.
    doc.file_encoding.source_images = None;
    let saved = save_to_bytes(&doc, &Default::default()).unwrap();
    let loaded = load_from_bytes_with(&saved, &LoadOptions { preserve_ids: false, ..Default::default() }).unwrap();
    assert_ne!(loaded.layers[1].id, edited);
    let exported = photocraft_io::export(&loaded, "gif", &Default::default()).unwrap().bytes;

    let frames = photocraft_codecs::decode_gif_frames(&exported, &Default::default()).unwrap();
    assert_eq!(frames.iter().map(|frame| frame.delay_ms).collect::<Vec<_>>(), [120, 70]);
    let white = [255; 4];
    let blue = [0, 0, 255, 255];
    let green = [0, 255, 0, 255];
    assert_eq!(frames[0].image.to_rgba8(), [blue, white, blue].concat());
    assert_eq!(frames[1].image.to_rgba8(), [green, white, [0; 4]].concat());
    let reopened = import("edited.gif", &exported).unwrap().document;
    assert_eq!(reopened.file_encoding.gif_animation.unwrap().repeat, Some(3));
}

/// A multi-size icon records its directory count and opens one size; a single-size icon
/// records nothing.
#[test]
fn a_multi_size_icon_records_its_entry_count() {
    let two = import("a.ico", &ico(2)).unwrap().document;
    assert_eq!(two.layers.len(), 1);
    assert_eq!(two.file_encoding.source_images, Some(2));
    assert_eq!(import("a.ico", &ico(1)).unwrap().document.file_encoding.source_images, None);
}
