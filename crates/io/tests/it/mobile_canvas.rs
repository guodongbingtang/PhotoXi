use photocraft_codecs::{ChannelLayout, Image};
use photocraft_doc::{BlendMode, LayerContent};
use photocraft_format::zip::ZipWriter;
use photocraft_geom::{Rect, Size};
use photocraft_io::{ImportOptions, ImportResult, export, import, import_with_options};
use plist::{Uid, Value};

const ID: &str = "01234567-89AB-CDEF-0123-456789ABCDEF";

fn record(out: &mut Vec<u8>, tag: [u8; 4], payload: &[u8]) {
    let len = u32::try_from(payload.len()).unwrap();
    out.extend(tag);
    out.extend(len.to_be_bytes());
    out.extend(payload);
    out.extend((-(i32::try_from(len).unwrap() + 8)).to_be_bytes());
}

fn ipv() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let rgb = vec![251, 13, 127, 24, 119, 213];
    let (project, png) = ipv_project(Size::new(2, 1), Size::new(2, 1), rgb);
    (project, png, vec![251, 13, 127, 255, 24, 119, 213, 255])
}

fn ipv_project(stored_size: Size, display_size: Size, rgb: Vec<u8>) -> (Vec<u8>, Vec<u8>) {
    let img = Image::from_u8(display_size.width, display_size.height, ChannelLayout::Rgb, rgb).unwrap();
    let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &Default::default()).unwrap();
    let mut project = Vec::new();
    let mut canvas = [0; 8].to_vec();
    canvas.extend(stored_size.width.to_be_bytes());
    canvas.extend(stored_size.height.to_be_bytes());
    record(&mut project, [1, 0, 1, 0], &canvas);
    let mut composite = vec![0; 8];
    composite.extend([255, 255, 255, 255, 0, 0, 0, 0]);
    composite.extend_from_slice(&(png.len() as u64).to_be_bytes()[2..]);
    composite.extend_from_slice(&png);
    record(&mut project, [1, 0, 5, 0], &composite);
    record(&mut project, [1, 0, 6, 0], b"metadata");
    (project, png)
}

fn as_dict(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Dictionary(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

fn archive(width: u32, height: u32, tile: u32, orientation: u32) -> Vec<u8> {
    let uid = |n| Value::Uid(Uid::new(n));
    let composite = as_dict([("UUID", uid(3)), ("sizeWidth", width.into()), ("sizeHeight", height.into())]);
    let doc = as_dict([("composite", uid(2)), ("tileSize", tile.into()), ("orientation", orientation.into()), ("SilicaDocumentArchiveDPIKey", 132.0.into())]);
    let archive = as_dict([
        ("$objects", vec!["$null".into(), doc, composite, ID.into()].into()),
        ("$archiver", "NSKeyedArchiver".into()),
        ("$top", as_dict([("root", uid(1))])),
    ]);
    let mut bytes = Vec::new();
    archive.to_writer_binary(&mut bytes).unwrap();
    bytes
}

fn raw_tile(red: &[u8]) -> Vec<u8> {
    let mut bytes = b"bv4-".to_vec();
    bytes.extend(((red.len() * 4) as u32).to_le_bytes());
    for r in red {
        bytes.extend([*r, 0, 0, 255]);
    }
    bytes.extend(b"bv4$");
    bytes
}

fn procreate(omit: Option<&str>) -> Vec<u8> {
    let mut zip = ZipWriter::new();
    zip.add("Document.archive", &archive(3, 3, 2, 3)).unwrap();
    zip.add("QuickLook/Thumbnail.png", b"deliberately not used").unwrap();
    for (coord, pixels) in [("0~0", &[7, 8, 4, 5][..]), ("1~0", &[9, 6]), ("0~1", &[1, 2]), ("1~1", &[3])] {
        if Some(coord) != omit {
            zip.add(&format!("{ID}/{coord}.lz4"), &raw_tile(pixels)).unwrap();
        }
    }
    zip.finish().unwrap()
}

fn pixels(result: &ImportResult, size: Size) -> Vec<u8> {
    assert!(result.source_read_only);
    assert!(!result.preview_only);
    assert!(result.warnings.iter().any(|w| w.contains("one editable layer")));
    let doc = &result.document;
    assert_eq!(doc.size, size);
    assert_eq!(doc.layers.len(), 1);
    let layer = &doc.layers[0];
    assert!(!layer.locks.all && !layer.locks.position && !layer.locks.transparency);
    let LayerContent::Raster(surface) = &layer.content else { panic!("expected an editable raster") };
    surface.to_interleaved(Rect::from_xywh(0, 0, size.width, size.height))
}

#[test]
fn ibispaint_opens_the_embedded_png_as_editable_pixels() {
    let (bytes, png, expected) = ipv();
    for name in ["art.IPV", "art.bin"] {
        let result = import(name, &bytes).unwrap();
        assert_eq!(pixels(&result, Size::new(2, 1)), expected);
        assert_eq!(result.document.layers[0].name, "图层1");
        assert!(export(&result.document, "out.ipv", &Default::default()).is_err());
    }
    let renamed_png = import("image.ipv", &png).unwrap();
    assert!(!renamed_png.source_read_only);
}

#[test]
fn procreate_uses_full_resolution_composite_tiles_in_display_order() {
    let result = import("art.PROCREATE", &procreate(None)).unwrap();
    assert_eq!(result.document.resolution_dpi, 132.0);
    let red: Vec<_> = pixels(&result, Size::new(3, 3)).as_chunks::<4>().0.iter().map(|pixel| pixel[0]).collect();
    assert_eq!(red, [3, 6, 9, 2, 5, 8, 1, 4, 7]);
    assert!(export(&result.document, "out.procreate", &Default::default()).is_err());
    let bundle = export(&result.document, "out.pcraft", &Default::default()).unwrap();
    let reopened = import("out.pcraft", &bundle.bytes).unwrap();
    assert!(!reopened.source_read_only);
    assert!(matches!(&reopened.document.layers[0].content, LayerContent::Raster(_)));
}

#[test]
fn truncated_or_oversized_mobile_projects_fail_cleanly() {
    let (ipv, _, _) = ipv();
    for cut in [0, 4, 11, ipv.len() / 2, ipv.len() - 1] {
        assert!(import("bad.ipv", &ipv[..cut]).is_err());
    }
    let bytes = procreate(None);
    for cut in [0, 4, bytes.len() / 2, bytes.len() - 1] {
        assert!(import("bad.procreate", &bytes[..cut]).is_err());
    }
    assert!(import("missing.procreate", &procreate(Some("1~0"))).is_err());
    let opts = ImportOptions { flat_max_pixel_bytes: 8, ..Default::default() };
    assert!(import_with_options("over-budget.procreate", &bytes, &opts).is_err());
}

#[test]
fn compressed_apple_blocks_use_the_preceding_output_as_dictionary() {
    let first: Vec<u8> = (0..64).flat_map(|red| [red, 0, 0, 255]).collect();
    let compressed = lz4_flex::block::compress_with_dict(&first, &first);
    assert!(compressed.len() < first.len());
    let mut bytes = b"bv4-".to_vec();
    bytes.extend(256u32.to_le_bytes());
    bytes.extend_from_slice(&first);
    bytes.extend(b"bv41");
    bytes.extend(256u32.to_le_bytes());
    bytes.extend((compressed.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&compressed);
    bytes.extend(b"bv4$");
    let zip_with_tile = |tile: &[u8]| {
        let mut zip = ZipWriter::new();
        zip.add("Document.archive", &archive(16, 8, 16, 1)).unwrap();
        zip.add(&format!("{ID}/0~0.lz4"), tile).unwrap();
        zip.finish().unwrap()
    };
    let result = import("blocks.procreate", &zip_with_tile(&bytes)).unwrap();
    let expected: Vec<_> = first.as_chunks::<64>().0.iter().rev().flatten().copied().collect();
    assert_eq!(pixels(&result, Size::new(16, 8)), expected.repeat(2));
    for cut in [0, 4, bytes.len() / 2, bytes.len() - 1] {
        assert!(import("truncated.procreate", &zip_with_tile(&bytes[..cut])).is_err());
    }
}

fn ipv_layer(id: u32, name: &[u8], parent: u32) -> Vec<u8> {
    let mut bytes = id.to_be_bytes().to_vec();
    bytes.push(1); // visible
    bytes.extend(0.75f32.to_be_bytes());
    bytes.extend(0u32.to_be_bytes()); // Normal
    bytes.extend(u32::MAX.to_be_bytes());
    bytes.extend(0x8000_0000u32.to_be_bytes());
    bytes.extend(u16::try_from(name.len()).unwrap().to_be_bytes());
    bytes.extend(name);
    bytes.extend([0; 8]);
    bytes.extend(parent.to_be_bytes());
    bytes.extend([0; 12]);
    bytes
}

fn ipv_state(size: Size, landscape: bool, project_id: &[u8], count: u32) -> Vec<u8> {
    let mut state = vec![0; 4];
    state.extend(u16::try_from(project_id.len()).unwrap().to_be_bytes());
    state.extend_from_slice(project_id);
    state.extend(0u16.to_be_bytes()); // Empty project name.
    state.extend(u64::from(landscape).to_be_bytes());
    state.extend([0; 42]);
    state.extend(size.width.to_be_bytes());
    state.extend(size.height.to_be_bytes());
    state.extend([0; 12]); // Empty display name and fixed fields before the layer count.
    state.extend(count.to_be_bytes());
    state
}

fn ipv_with_group(skip: u16, project_id: &[u8]) -> Vec<u8> {
    let (mut project, _, _) = ipv();
    let mut state = ipv_state(Size::new(2, 1), false, project_id, 2);
    let mut group = ipv_layer(7, b"Group", (-5i32) as u32);
    group[4] = 0;
    record(&mut state, [3, 0, 4, 3], &group);
    let mut ink = ipv_layer(3, b"Ink\xed\xa0\xbd\xed\xb8\x80", 7);
    ink[4] = 3;
    record(&mut state, [3, 0, 4, 2], &ink);

    let img = Image::from_u8(1, 1, ChannelLayout::Rgba, vec![10, 100, 170, 255]).unwrap();
    ipv_pixels(&mut project, 3, [2u32, 1, 2, 1, 0, 0], img, &[(skip, 1)]);
    record(&mut project, [1, 0, 6, 0], &state);
    project
}

fn ipv_pixels(project: &mut Vec<u8>, id: u32, geometry: [u32; 6], img: Image, runs: &[(u16, u16)]) {
    let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &Default::default()).unwrap();
    let mut packed = b"RPNG".to_vec();
    packed.extend(45u32.to_be_bytes());
    packed.extend([0; 5]);
    for field in geometry.into_iter().chain([img.width(), img.height(), 0, 0]) {
        packed.extend(field.to_be_bytes());
    }
    packed.extend(((runs.len() * 4) as u32).to_be_bytes());
    for (skip, copy) in runs {
        packed.extend(skip.to_be_bytes());
        packed.extend(copy.to_be_bytes());
    }
    packed.extend(u32::try_from(png.len()).unwrap().to_be_bytes());
    packed.extend(png);

    let mut snapshot = vec![0; 8];
    snapshot.extend(id.to_be_bytes());
    snapshot.extend(1u32.to_be_bytes());
    snapshot.extend([4, 0]);
    snapshot.extend(u32::try_from(packed.len()).unwrap().to_be_bytes());
    snapshot.extend(packed);
    record(project, [1, 0, 5, 0], &snapshot);
}

#[test]
fn ibispaint_rebuilds_sparse_rpng_pixels_inside_their_editable_group() {
    let mut result = import("layered.ipv", &ipv_with_group(1, b"project")).unwrap();
    assert!(result.source_read_only);
    let group = &mut result.document.layers[0];
    assert_eq!(group.name, "Group");
    assert!(!group.visible);
    let ink = &mut group.children_mut().unwrap()[0];
    assert_eq!(ink.name, "Ink😀");
    assert!(ink.clipped);
    assert_eq!(ink.opacity, 0.75);
    let surface = ink.surface_mut().unwrap();
    let crop = Rect::from_xywh(0, 0, 2, 1);
    assert_eq!(surface.to_interleaved(crop), [0, 0, 0, 0, 10, 100, 170, 255]);
    surface.try_write_interleaved(Rect::from_xywh(1, 0, 1, 1), &[100, 0, 0, 255]).unwrap();
    let saved = export(&result.document, "edited.pcraft", &Default::default()).unwrap();
    let saved = import("edited.pcraft", &saved.bytes).unwrap();
    let ink = &saved.document.layers[0].children().unwrap()[0];
    assert_eq!(ink.surface().unwrap().to_interleaved(crop), [0, 0, 0, 0, 100, 0, 0, 255]);

    let malformed = import("bad-runs.ipv", &ipv_with_group(2, b"project")).unwrap();
    assert!(malformed.warnings.iter().any(|w| w.contains("RPNG")));
    assert!(malformed.document.layers[0].surface().is_some());
}

#[test]
fn ibispaint_reads_the_layer_table_after_an_older_project_identifier() {
    let result = import("legacy.ipv", &ipv_with_group(1, b"project\xc0\x80")).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let group = &result.document.layers[0];
    assert_eq!(group.name, "Group");
    assert_eq!(group.children().unwrap()[0].name, "Ink😀");
}

#[test]
fn ibispaint_localizes_default_names_and_omits_the_paper_record() {
    let (mut project, _, _) = ipv();
    let mut state = ipv_state(Size::new(2, 1), false, b"sample", 4);
    let root = (-5i32) as u32;
    record(&mut state, [3, 0, 4, 3], &ipv_layer(53, b"", root));
    for (id, name) in [(7u32, &b"Layer 7"[..]), (8, &b"Layer 8 notes"[..])] {
        record(&mut state, [3, 0, 4, 2], &ipv_layer(id, name, 53));
        let mut snapshot = vec![0; 8];
        snapshot.extend(id.to_be_bytes());
        snapshot.extend(1u32.to_be_bytes());
        snapshot.extend([4, 0]);
        snapshot.extend(0u32.to_be_bytes());
        record(&mut project, [1, 0, 5, 0], &snapshot);
    }
    record(&mut state, [3, 0, 4, 2], &ipv_layer(u32::MAX, b"Paper", root));
    record(&mut project, [1, 0, 6, 0], &state);

    let result = import("names.ipv", &project).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let [group] = result.document.layers.as_slice() else { panic!("expected one top-level group") };
    assert_eq!(group.name, "图层53");
    let children = group.children().unwrap();
    assert_eq!(children.iter().map(|layer| layer.name.as_str()).collect::<Vec<_>>(), ["图层7", "Layer 8 notes"]);

    let (mut blank, _, _) = ipv();
    let mut state = ipv_state(Size::new(2, 1), false, b"sample", 1);
    record(&mut state, [3, 0, 4, 2], &ipv_layer(u32::MAX, b"Paper", root));
    record(&mut blank, [1, 0, 6, 0], &state);
    let result = import("paper-only.ipv", &blank).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert!(result.document.layers.is_empty());
}

#[test]
fn ibispaint_uses_bottom_up_packed_rows_and_places_the_crop_in_both_orientations() {
    let size = Size::new(4, 5);
    for (landscape, display, checked, expected) in
        [(false, size, Rect::from_xywh(1, 2, 2, 2), [0, 10, 20, 0]), (true, Size::new(5, 4), Rect::from_xywh(1, 1, 2, 2), [20, 0, 0, 10])]
    {
        let (mut project, _) = ipv_project(size, display, vec![0; 60]);
        let mut state = ipv_state(size, landscape, b"sample", 1);
        record(&mut state, [3, 0, 4, 2], &ipv_layer(3, b"Ink", (-5i32) as u32));
        let packed = Image::from_u8(1, 2, ChannelLayout::Rgba, vec![10, 0, 0, 255, 20, 0, 0, 255]).unwrap();
        ipv_pixels(&mut project, 3, [4, 5, 2, 2, 1, 1], packed, &[(0, 1), (2, 1)]);
        record(&mut project, [1, 0, 6, 0], &state);
        let result = import("turned.ipv", &project).unwrap();
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        let surface = result.document.layers[0].surface().unwrap();
        assert_eq!(surface.content_bounds(), checked);
        let red: Vec<_> = surface.to_interleaved(checked).as_chunks::<4>().0.iter().map(|pixel| pixel[0]).collect();
        assert_eq!(red, expected);
    }
}

fn ipv_text_object(x: f32, label: &[u8]) -> Vec<u8> {
    let mut data = vec![0; 93];
    data[4..8].copy_from_slice(&[0, 1, 0, 3]);
    for (slot, value) in data[8..40].as_chunks_mut::<4>().0.iter_mut().zip([x, 0.0, 2.0, 1.0, 1.0, 1.0, 0.0, 1.0]) {
        *slot = value.to_be_bytes();
    }
    data[89..93].copy_from_slice(&[1, 2, 3, 255]);
    data.extend((label.len() as u16).to_be_bytes());
    data.extend(label);
    data.extend(4u16.to_be_bytes());
    data.extend(b"Test");
    data.extend(12f32.to_be_bytes());
    data.extend([0; 28]);
    data
}

#[test]
fn ibispaint_restores_individual_text_objects_without_copying_visible_pixels() {
    let size = Size::new(12, 1);
    let (mut project, _) = ipv_project(size, size, vec![0; 36]);
    let mut state = ipv_state(size, false, b"sample", 1);
    let mut layer = ipv_layer(3, b"Layer 3", (-5i32) as u32);
    layer[4] = 0x21;
    record(&mut state, [3, 0, 4, 2], &layer);
    let packed = Image::from_u8(2, 1, ChannelLayout::Rgba, vec![24, 0, 0, 255, 123, 0, 0, 255]).unwrap();
    ipv_pixels(&mut project, 3, [12, 1, 12, 1, 0, 0], packed, &[(1, 1), (7, 1), (2, 0)]);
    let mut objects = vec![0; 19];
    objects[8..12].copy_from_slice(&3u32.to_be_bytes());
    objects[15..19].copy_from_slice(&2u32.to_be_bytes());
    record(&mut objects, [4, 0, 14, 1], &ipv_text_object(0.0, b"Left"));
    record(&mut objects, [4, 0, 14, 1], &ipv_text_object(8.0, b"Right"));
    objects.extend([0; 4]);
    record(&mut project, [1, 0, 9, 0], &objects);
    record(&mut project, [1, 0, 6, 0], &state);
    let result = import("labels.ipv", &project).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let labels = &result.document.layers[0];
    assert_eq!(labels.name, "图层3");
    assert_eq!(labels.opacity, 0.75);
    let children = labels.children().unwrap();
    assert_eq!(children.len(), 2);
    for (child, (label, x, pixel)) in children.iter().zip([("Left", 1, 24), ("Right", 9, 123)]) {
        let LayerContent::Text(text) = &child.content else { panic!("expected editable text") };
        assert_eq!(text.text, label);
        let bounds = Rect::from_xywh(x, 0, 1, 1);
        let cache = text.cache.as_ref().unwrap();
        assert_eq!(cache.content_bounds(), bounds);
        assert_eq!(cache.to_interleaved(bounds), [pixel, 0, 0, 255]);
    }
}

#[test]
fn ibispaint_restores_the_text_outline_as_a_separate_layer_effect() {
    use photocraft_doc::{Effect, FxPaint, StrokePosition};

    let size = Size::new(5, 5);
    let (mut project, _) = ipv_project(size, size, vec![0; 75]);
    let mut state = ipv_state(size, false, b"sample", 1);
    let mut layer = ipv_layer(3, b"Label", (-5i32) as u32);
    layer[4] = 0x21;
    record(&mut state, [3, 0, 4, 2], &layer);

    let mut pixels = Vec::new();
    for y in 0..5 {
        for x in 0..5 {
            pixels.extend(if (1..=3).contains(&x) && (1..=3).contains(&y) { [1, 2, 3, 255] } else { [200, 100, 50, 255] });
        }
    }
    let packed = Image::from_u8(5, 5, ChannelLayout::Rgba, pixels).unwrap();
    ipv_pixels(&mut project, 3, [5, 5, 5, 5, 0, 0], packed, &[(0, 25)]);
    let mut objects = vec![0; 19];
    objects[8..12].copy_from_slice(&3u32.to_be_bytes());
    objects[15..19].copy_from_slice(&1u32.to_be_bytes());
    let mut object = ipv_text_object(0.0, b"Label");
    let style = object.len() - 32;
    object[style + 8..style + 12].copy_from_slice(&[200, 100, 50, 255]);
    object[style + 12..style + 16].copy_from_slice(&2f32.to_be_bytes());
    record(&mut objects, [4, 0, 14, 1], &object);
    objects.extend([0; 4]);
    record(&mut project, [1, 0, 9, 0], &objects);
    record(&mut project, [1, 0, 6, 0], &state);

    let result = import("outline.ipv", &project).unwrap();
    let layer = &result.document.layers[0];
    let LayerContent::Text(text) = &layer.content else { panic!("expected editable text") };
    assert!(text.keep_cache_on_edit_start);
    assert_eq!(text.cache.as_ref().unwrap().content_bounds(), Rect::from_xywh(1, 1, 3, 3));
    let [Effect::Stroke(stroke)] = layer.effects.items.as_slice() else { panic!("expected editable outline") };
    assert_eq!(stroke.position, StrokePosition::Outside);
    assert_eq!(stroke.size, 1.0);
    let FxPaint::Color(stroke_color) = stroke.paint else { panic!("expected solid stroke") };
    assert_eq!(stroke_color.to_rgba8(), [200, 100, 50, 255]);
    let native = export(&result.document, "outline.pcraft", &Default::default()).unwrap();
    let reopened = import("outline.pcraft", &native.bytes).unwrap();
    assert_eq!(reopened.document.layers[0].content, layer.content);
    assert_eq!(reopened.document.layers[0].effects, layer.effects);
}

fn layered_procreate(group_child: u64) -> Vec<u8> {
    let second_id = "11234567-89AB-CDEF-0123-456789ABCDEF";
    let uid = |n| Value::Uid(Uid::new(n));
    let composite = as_dict([("UUID", uid(3)), ("sizeWidth", 1u32.into()), ("sizeHeight", 1u32.into())]);
    let doc = as_dict([("composite", uid(2)), ("tileSize", 1u32.into()), ("unwrappedLayers", uid(4)), ("backgroundColor", uid(14))]);
    let group = as_dict([("children", uid(6)), ("name", uid(10)), ("$class", uid(8))]);
    let ink = as_dict([
        ("UUID", uid(9)),
        ("sizeWidth", 1u32.into()),
        ("sizeHeight", 1u32.into()),
        ("$class", uid(11)),
        ("name", uid(12)),
        ("opacity", 0.5.into()),
        ("clipped", true.into()),
        ("preserve", true.into()),
    ]);
    let base = as_dict([("UUID", uid(3)), ("sizeWidth", 1u32.into()), ("sizeHeight", 1u32.into()), ("$class", uid(11))]);
    let objects = vec![
        "$null".into(),
        doc,
        composite,
        ID.into(),
        vec![uid(5), uid(7)].into(),
        group,
        vec![uid(group_child)].into(),
        base,
        as_dict([("$classname", "SilicaGroup".into())]),
        second_id.into(),
        "Art group".into(),
        as_dict([("$classname", "SilicaLayer".into())]),
        "Ink".into(),
        ink,
        Value::Data([1.0f32; 4].into_iter().flat_map(f32::to_le_bytes).collect()),
    ];
    let archive = as_dict([("$objects", objects.into()), ("$archiver", "NSKeyedArchiver".into()), ("$top", as_dict([("root", uid(1))]))]);
    let mut bytes = Vec::new();
    archive.to_writer_binary(&mut bytes).unwrap();
    let mut zip = ZipWriter::new();
    zip.add("Document.archive", &bytes).unwrap();
    zip.add(&format!("{ID}/0~0.lz4"), &raw_tile(&[123])).unwrap();
    let mut tile = b"bv4-\x04\0\0\0".to_vec();
    tile.extend([0, 0, 64, 128]);
    tile.extend(b"bv4$");
    zip.add(&format!("{second_id}/0~0.lz4"), &tile).unwrap();
    zip.finish().unwrap()
}

#[test]
fn procreate_restores_hierarchy_clipping_and_associated_alpha() {
    let result = import("art.procreate", &layered_procreate(13)).unwrap();
    assert!(result.source_read_only);
    let layers = &result.document.layers;
    assert_eq!(layers.len(), 2);
    assert!(layers[0].surface().is_some());
    assert_eq!(layers[1].name, "Art group");
    let ink = &layers[1].children().unwrap()[0];
    assert_eq!(ink.name, "Ink");
    assert_eq!(ink.opacity, 0.5);
    assert_eq!(ink.blend, BlendMode::Normal);
    assert!(ink.clipped && ink.locks.transparency);
    assert_eq!(ink.surface().unwrap().to_interleaved(Rect::from_xywh(0, 0, 1, 1)), [0, 0, 128, 128]);

    let cyclic = import("cyclic.procreate", &layered_procreate(5)).unwrap();
    assert!(cyclic.warnings.iter().any(|w| w.contains("cyclic")));
    assert_eq!(cyclic.document.layers.len(), 1);
}

#[test]
fn procreate_restores_mask_and_attributed_text_and_keeps_the_texture() {
    let mask_id = "11234567-89AB-CDEF-0123-456789ABCDEF";
    let uid = |n| Value::Uid(Uid::new(n));
    let doc = as_dict([
        ("composite", uid(2)),
        ("tileSize", 1u32.into()),
        ("orientation", 4u32.into()),
        ("unwrappedLayers", uid(4)),
        ("SilicaDocumentArchiveDPIKey", 144.0.into()),
    ]);
    let composite = as_dict([("UUID", uid(3)), ("sizeWidth", 2u32.into()), ("sizeHeight", 1u32.into())]);
    let paint = as_dict([
        ("UUID", uid(3)),
        ("$class", uid(6)),
        ("sizeWidth", 2u32.into()),
        ("sizeHeight", 1u32.into()),
        ("mask", uid(7)),
        ("text", uid(9)),
        ("blend", 6u32.into()),
    ]);
    let mask = as_dict([("UUID", uid(8)), ("type", 3u32.into()), ("hidden", true.into())]);
    let text = as_dict([("attributedString", uid(10)), ("transform", uid(11))]);
    let attributed = as_dict([("NSString", uid(12)), ("NSAttributes", uid(13)), ("NSAttributeInfo", uid(14))]);
    let first_style = as_dict([("NS.keys", vec![uid(17), uid(18)].into()), ("NS.objects", vec![uid(19), uid(20)].into())]);
    let objects = vec![
        "$null".into(),
        doc,
        composite,
        ID.into(),
        vec![uid(5)].into(),
        paint,
        as_dict([("$classname", "SilicaLayer".into())]),
        mask,
        mask_id.into(),
        text,
        attributed,
        "[1,0,0,1,3,5]".into(),
        as_dict([("NS.string", uid(21))]),
        as_dict([("NS.objects", vec![uid(15), uid(16)].into())]),
        as_dict([("NS.data", Value::Data(vec![2, 0, 1, 1]))]),
        first_style,
        as_dict([("_CFN", "Other".into()), ("_CFZ", 36.0.into())]),
        "_CFN".into(),
        "_CFZ".into(),
        "Example".into(),
        24.0.into(),
        "😀A".into(),
    ];
    let archive = as_dict([("$objects", objects.into()), ("$archiver", "NSKeyedArchiver".into()), ("$top", as_dict([("root", uid(1))]))]);
    let mut bytes = Vec::new();
    archive.to_writer_binary(&mut bytes).unwrap();
    let mut zip = ZipWriter::new();
    zip.add("Document.archive", &bytes).unwrap();
    zip.add(&format!("{ID}/0~0.lz4"), &raw_tile(&[91])).unwrap();
    zip.add(&format!("{mask_id}/0~0.lz4"), b"bv4-\x01\0\0\0\x40bv4$").unwrap();
    let result = import("type.procreate", &zip.finish().unwrap()).unwrap();
    let layer = &result.document.layers[0];
    let LayerContent::Text(text) = &layer.content else { panic!("expected editable text") };
    assert_eq!(result.document.size, Size::new(1, 2));
    assert_eq!(layer.name, "😀A");
    assert_eq!(layer.blend, BlendMode::Difference);
    assert_eq!(text.text, "😀A");
    assert_eq!(
        text.runs.iter().map(|r| (r.len, r.style.size_pt, r.style.font_family.as_str())).collect::<Vec<_>>(),
        [(4, 12.0, "Example"), (1, 18.0, "Other")]
    );
    assert_eq!(text.transform.m, [0.0, 1.0, -1.0, 0.0, -19.0, 3.0]);
    let canvas = Rect::from_size(result.document.size);
    assert_eq!(text.cache.as_ref().unwrap().to_interleaved(canvas), [91, 0, 0, 255, 0, 0, 0, 0]);
    let mask = layer.mask.as_ref().unwrap();
    assert!(!mask.enabled);
    assert_eq!(mask.surface.to_interleaved(canvas), [64, 255]);
    let native = export(&result.document, "edited.pcraft", &Default::default()).unwrap();
    let reopened = import("edited.pcraft", &native.bytes).unwrap();
    assert_eq!(reopened.document.layers[0].content, layer.content);
    assert_eq!(reopened.document.layers[0].mask, layer.mask);
}
