use std::io::Cursor;

use mtk_package::{
    ChunkWriteOptions, MtkPackageReader, MtkPackageWriter, PackageError, PackageManifest,
    PackageProfile, ScenePackageReader,
};

#[test]
fn zero_length_chunk_roundtrips_without_false_overlap() {
    let mut cursor = Cursor::new(Vec::new());
    let mut writer =
        MtkPackageWriter::new(&mut cursor, PackageProfile::AssetCache, [0x42; 16]).expect("new");
    writer
        .add_chunk(*b"META", "empty_chunk", b"", &ChunkWriteOptions::raw())
        .expect("add empty");
    writer
        .add_chunk(*b"META", "non_empty", b"hello", &ChunkWriteOptions::raw())
        .expect("add non-empty");
    writer.finish().expect("finish");

    let reader = MtkPackageReader::from_bytes(cursor.into_inner()).expect("read back");
    assert_eq!(
        reader
            .read_chunk_decompressed("empty_chunk")
            .expect("empty"),
        b""
    );
    assert_eq!(
        reader.read_chunk_decompressed("non_empty").expect("hello"),
        b"hello"
    );
}

#[test]
fn writer_rejects_empty_and_duplicate_chunk_identifiers() {
    let mut cursor = Cursor::new(Vec::new());
    let mut writer =
        MtkPackageWriter::new(&mut cursor, PackageProfile::AssetCache, [0x11; 16]).expect("new");

    assert!(matches!(
        writer.add_chunk(*b"META", "", b"abc", &ChunkWriteOptions::raw()),
        Err(PackageError::InvalidToc(_))
    ));

    writer
        .add_chunk(*b"META", "dup/id", b"one", &ChunkWriteOptions::raw())
        .expect("first insert");
    assert!(matches!(
        writer.add_chunk(*b"META", "dup/id", b"two", &ChunkWriteOptions::raw()),
        Err(PackageError::InvalidToc(_))
    ));
}

#[test]
fn scene_read_atlas_textures_verifies_crc_and_decompresses() {
    let mut cursor = Cursor::new(Vec::new());
    let mut writer =
        MtkPackageWriter::new(&mut cursor, PackageProfile::SceneInterchange, [0; 16])
            .expect("new");
    let manifest = PackageManifest::new_scene([0, 0, 0, 1, 1, 1], 0);
    writer
        .add_json_chunk(*b"META", "manifest", &manifest, &ChunkWriteOptions::raw())
        .expect("manifest");
    // Store an atlas texture chunk with Zstd compression (repetitive payload so Zstd wins).
    let payload = vec![0xAAu8; 4096];
    writer
        .add_chunk(
            *b"ATLS",
            "atlas/textures/scene_chunk_001.png",
            &payload,
            &ChunkWriteOptions::zstd_fast(),
        )
        .expect("atlas chunk");
    writer.finish().expect("finish");

    let bytes = cursor.into_inner();
    let scene = ScenePackageReader::from_bytes(bytes.clone()).expect("open scene");
    let textures = scene.read_atlas_textures().expect("read textures");
    assert_eq!(
        textures
            .get("atlas/textures/scene_chunk_001.png")
            .map(Vec::as_slice),
        Some(payload.as_slice())
    );

    // Corrupt a byte inside the compressed atlas chunk payload; read_atlas_textures must reject it.
    let mut corrupted = bytes;
    let raw_len = scene
        .inner_reader()
        .get_chunk_raw("atlas/textures/scene_chunk_001.png")
        .expect("raw")
        .len();
    // Flip a byte near the end of the atlas chunk (after manifest at 64, aligned at next 64B boundary).
    let flip_idx = corrupted.len().saturating_sub(raw_len + 128).max(64);
    for idx in 64..corrupted.len() {
        if idx >= flip_idx {
            corrupted[idx] ^= 0xFF;
            break;
        }
    }
    // Check that either header/TOC or CRC verification catches corruption cleanly.
    if let Ok(corrupt_scene) = ScenePackageReader::from_bytes(corrupted) {
        assert!(corrupt_scene.read_atlas_textures().is_err());
    }
}
