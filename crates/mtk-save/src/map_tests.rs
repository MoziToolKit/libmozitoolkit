use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;

use super::*;

fn push_nbt_string(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u16).to_be_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn push_tag_header(buf: &mut Vec<u8>, tag_type: u8, name: &str) {
    buf.push(tag_type);
    push_nbt_string(buf, name);
}

fn build_synthetic_map_nbt(
    data_version: Option<i32>,
    dimension: Result<&str, i8>,
    center_x: i32,
    center_z: i32,
    scale: i8,
    locked: bool,
    colors: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::new();
    // Root compound ""
    push_tag_header(&mut buf, 10, "");
    if let Some(dv) = data_version {
        push_tag_header(&mut buf, 3, "DataVersion");
        buf.extend_from_slice(&dv.to_be_bytes());
    }
    // `data` compound
    push_tag_header(&mut buf, 10, "data");
    match dimension {
        Ok(dim_str) => {
            push_tag_header(&mut buf, 8, "dimension");
            push_nbt_string(&mut buf, dim_str);
        }
        Err(dim_byte) => {
            push_tag_header(&mut buf, 1, "dimension");
            buf.push(dim_byte as u8);
        }
    }
    push_tag_header(&mut buf, 3, "xCenter");
    buf.extend_from_slice(&center_x.to_be_bytes());
    push_tag_header(&mut buf, 3, "zCenter");
    buf.extend_from_slice(&center_z.to_be_bytes());
    push_tag_header(&mut buf, 1, "scale");
    buf.push(scale as u8);
    push_tag_header(&mut buf, 1, "locked");
    buf.push(u8::from(locked));
    push_tag_header(&mut buf, 1, "trackingPosition");
    buf.push(1);
    push_tag_header(&mut buf, 1, "unlimitedTracking");
    buf.push(0);
    // TAG_Byte_Array = 7
    push_tag_header(&mut buf, 7, "colors");
    buf.extend_from_slice(&(colors.len() as i32).to_be_bytes());
    buf.extend_from_slice(colors);
    // End `data`
    buf.push(0);
    // End root
    buf.push(0);
    buf
}

fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

#[test]
fn decode_map_color_matches_vanilla_palette_and_shades() {
    // Base ID 0 (NONE) is transparent for all 4 shade bits.
    for shade in 0..4u8 {
        assert_eq!(decode_map_color_rgba(shade), [0, 0, 0, 0]);
    }

    // Undefined IDs 62 and 63 are also transparent.
    assert_eq!(decode_map_color_rgba(62 << 2), [0, 0, 0, 0]);
    assert_eq!(decode_map_color_rgba((63 << 2) | 2), [0, 0, 0, 0]);

    // GRASS (id=1, rgb=0x7FB238 = (127, 178, 56)):
    // HIGH (shade=2, mod=255) -> exact base color
    assert_eq!(decode_map_color_rgba((1 << 2) | 2), [127, 178, 56, 255]);
    // LOW (shade=0, mod=180) -> (127*180/255, 178*180/255, 56*180/255) = (89, 125, 39)
    assert_eq!(decode_map_color_rgba(1 << 2), [89, 125, 39, 255]);
    // NORMAL (shade=1, mod=220) -> (127*220/255, 178*220/255, 56*220/255) = (109, 153, 48)
    assert_eq!(decode_map_color_rgba((1 << 2) | 1), [109, 153, 48, 255]);
    // LOWEST (shade=3, mod=135) -> (127*135/255, 178*135/255, 56*135/255) = (67, 94, 29)
    assert_eq!(decode_map_color_rgba((1 << 2) | 3), [67, 94, 29, 255]);

    // SNOW (id=8, rgb=0xFFFFFF) -> exact modifier values
    assert_eq!(decode_map_color_rgba(8 << 2), [180, 180, 180, 255]);
    assert_eq!(decode_map_color_rgba((8 << 2) | 1), [220, 220, 220, 255]);
    assert_eq!(decode_map_color_rgba((8 << 2) | 2), [255, 255, 255, 255]);
    assert_eq!(decode_map_color_rgba((8 << 2) | 3), [135, 135, 135, 255]);

    // GLOW_LICHEN (id=61, rgb=0x7FA796 = (127, 167, 150))
    assert_eq!(decode_map_color_rgba((61 << 2) | 2), [127, 167, 150, 255]);
}

#[test]
fn from_bytes_decodes_gzipped_modern_map_and_rgba8() {
    let mut colors = vec![0u8; MAP_PIXEL_COUNT];
    colors[0] = (1 << 2) | 2; // GRASS HIGH
    colors[1] = (4 << 2) | 2; // FIRE HIGH (255, 0, 0)
    colors[MAP_PIXEL_COUNT - 1] = (12 << 2) | 1; // WATER NORMAL

    let raw_nbt = build_synthetic_map_nbt(
        Some(4325),
        Ok("minecraft:overworld"),
        -128,
        256,
        2,
        true,
        &colors,
    );
    let gz = gzip_bytes(&raw_nbt);

    let map = FilledMapData::from_bytes(&gz).expect("valid gzipped map_0.dat");
    assert_eq!(map.data_version, 4325);
    assert_eq!(map.dimension, "minecraft:overworld");
    assert_eq!(map.center_x, -128);
    assert_eq!(map.center_z, 256);
    assert_eq!(map.scale, 2);
    assert!(map.locked);
    assert!(map.tracking_position);
    assert!(!map.unlimited_tracking);
    assert_eq!(map.colors.len(), MAP_PIXEL_COUNT);

    let rgba = map.decode_rgba8();
    assert_eq!(rgba.len(), MAP_RGBA8_BYTE_LEN);
    assert_eq!(&rgba[0..4], &[127, 178, 56, 255]);
    assert_eq!(&rgba[4..8], &[255, 0, 0, 255]);
    assert_eq!(&rgba[8..12], &[0, 0, 0, 0]);
    assert_eq!(
        &rgba[MAP_RGBA8_BYTE_LEN - 4..MAP_RGBA8_BYTE_LEN],
        &decode_map_color_rgba((12 << 2) | 1)
    );

    let mut into_buf = vec![0u8; MAP_RGBA8_BYTE_LEN];
    map.decode_rgba8_into(&mut into_buf)
        .expect("decode_rgba8_into");
    assert_eq!(into_buf, rgba);
}

#[test]
fn from_bytes_supports_uncompressed_and_legacy_numeric_dimension() {
    let colors = vec![(8 << 2) | 2; MAP_PIXEL_COUNT];
    let raw_nbt = build_synthetic_map_nbt(None, Err(-1), 0, 0, 7, false, &colors);
    let map = FilledMapData::from_bytes(&raw_nbt).expect("valid uncompressed legacy map");
    assert_eq!(map.dimension, "minecraft:the_nether");
    assert_eq!(map.scale, 4, "scale must clamp to vanilla MAX_SCALE=4");
}

#[test]
fn read_from_world_resolves_modern_and_classic_paths() {
    let tmp = std::env::temp_dir().join(format!(
        "mtk_save_map_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let classic_dir = tmp.join("data");
    let modern_dir = classic_dir.join("minecraft");
    std::fs::create_dir_all(&modern_dir).unwrap();

    let classic_colors = vec![(4 << 2) | 2; MAP_PIXEL_COUNT];
    let modern_colors = vec![(1 << 2) | 2; MAP_PIXEL_COUNT];

    let classic_path = classic_dir.join("map_7.dat");
    std::fs::write(
        &classic_path,
        gzip_bytes(&build_synthetic_map_nbt(
            Some(3700),
            Ok("minecraft:overworld"),
            10,
            20,
            0,
            false,
            &classic_colors,
        )),
    )
    .unwrap();

    // Only classic exists -> resolves classic
    let loaded_classic = FilledMapData::read_from_world(&tmp, 7).expect("classic map_7.dat");
    assert_eq!(loaded_classic.center_x, 10);
    assert_eq!(loaded_classic.colors[0], (4 << 2) | 2);

    // Add modern 1.21.9+/26.x path -> modern takes precedence
    let modern_path = modern_dir.join("map_7.dat");
    std::fs::write(
        &modern_path,
        gzip_bytes(&build_synthetic_map_nbt(
            Some(4600),
            Ok("minecraft:overworld"),
            99,
            88,
            1,
            true,
            &modern_colors,
        )),
    )
    .unwrap();

    let loaded_modern = FilledMapData::read_from_world(&tmp, 7).expect("modern map_7.dat");
    assert_eq!(loaded_modern.center_x, 99);
    assert_eq!(loaded_modern.colors[0], (1 << 2) | 2);

    // Add MC 26.x `data/minecraft/maps/<id>.dat` path -> highest precedence
    let v26_dir = modern_dir.join("maps");
    std::fs::create_dir_all(&v26_dir).unwrap();
    let v26_colors = vec![(12 << 2) | 2; MAP_PIXEL_COUNT];
    std::fs::write(
        v26_dir.join("7.dat"),
        gzip_bytes(&build_synthetic_map_nbt(
            Some(4700),
            Ok("minecraft:overworld"),
            321,
            654,
            0,
            true,
            &v26_colors,
        )),
    )
    .unwrap();

    let loaded_v26 = FilledMapData::read_from_world(&tmp, 7).expect("26.x maps/7.dat");
    assert_eq!(loaded_v26.center_x, 321);
    assert_eq!(loaded_v26.colors[0], (12 << 2) | 2);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn rejects_invalid_colors_length_and_bad_rgba_buffer() {
    let short_colors = vec![0u8; 100];
    let raw_nbt = build_synthetic_map_nbt(
        Some(4325),
        Ok("minecraft:overworld"),
        0,
        0,
        0,
        false,
        &short_colors,
    );
    let err = FilledMapData::from_bytes(&raw_nbt).unwrap_err();
    assert!(err.to_string().contains("Invalid map colors length"));

    let valid_colors = vec![0u8; MAP_PIXEL_COUNT];
    let map = FilledMapData::from_bytes(&build_synthetic_map_nbt(
        Some(4325),
        Ok("minecraft:overworld"),
        0,
        0,
        0,
        false,
        &valid_colors,
    ))
    .unwrap();
    let mut small_buf = vec![0u8; 16];
    assert!(map.decode_rgba8_into(&mut small_buf).is_err());
}
