use super::*;

fn make_temp_dir(tag: &str) -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("mtk_save_{tag}_{}_{}", std::process::id(), unique));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_single_chunk_mca(comp_type: u8, payload: &[u8]) -> Vec<u8> {
    let declared_len = (payload.len() + 1) as u32;
    let sectors_needed = (payload.len() + 5).div_ceil(SECTOR_SIZE) as u8;
    let mut bytes = vec![0u8; SECTOR_SIZE * (2 + sectors_needed as usize)];
    bytes[0..3].copy_from_slice(&[0, 0, 2]);
    bytes[3] = sectors_needed;
    let data_offset = SECTOR_SIZE * 2;
    bytes[data_offset..data_offset + 4].copy_from_slice(&declared_len.to_be_bytes());
    bytes[data_offset + 4] = comp_type;
    bytes[data_offset + 5..data_offset + 5 + payload.len()].copy_from_slice(payload);
    bytes
}

fn with_temp_mca<F>(tag: &str, mca_bytes: &[u8], f: F)
where
    F: FnOnce(&Path, &Path),
{
    let dir = make_temp_dir(tag);
    let path = dir.join("r.0.0.mca");
    std::fs::write(&path, mca_bytes).unwrap();
    f(&dir, &path);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_region_chunk_indexing() {
    assert_eq!(RegionFile::<File>::chunk_index(0, 0), 0);
    assert_eq!(RegionFile::<File>::chunk_index(1, 0), 1);
    assert_eq!(RegionFile::<File>::chunk_index(0, 1), 32);
    assert_eq!(RegionFile::<File>::chunk_index(31, 31), 1023);

    // Negative coordinates wrap using Euclidean remainder
    assert_eq!(RegionFile::<File>::chunk_index(-1, -1), 31 + 31 * 32);
    assert_eq!(RegionFile::<File>::chunk_index(-32, 0), 0);
}

#[test]
fn test_region_file_reads_gzip_chunk() {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    let payload = b"gzip-compressed chunk payload".repeat(16);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&payload).unwrap();
    let compressed = encoder.finish().unwrap();
    assert!(compressed.len() + 5 < SECTOR_SIZE);

    let mca = build_single_chunk_mca(1, &compressed);
    with_temp_mca("gzip", &mca, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let decoded = region
            .read_chunk_decompressed(0, 0)
            .unwrap()
            .expect("gzip chunk should be present");
        assert_eq!(decoded, payload);
    });
}

#[test]
fn test_region_file_reads_lz4_chunk() {
    let payload = b"lz4-compressed chunk payload".repeat(12);
    let compressed = crate::format::lz4::test_helpers::encode_raw_lz4_stream(&payload);
    let mca = build_single_chunk_mca(4, &compressed);
    with_temp_mca("lz4", &mca, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let decoded = region
            .read_chunk_decompressed(0, 0)
            .unwrap()
            .expect("lz4 chunk should be present");
        assert_eq!(decoded, payload);
    });
}

#[test]
fn test_region_file_reads_external_mcc_chunk() {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    let payload_zlib = b"external zlib mcc payload".repeat(20);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&payload_zlib).unwrap();
    let zlib_bytes = encoder.finish().unwrap();

    let mca_zlib = build_single_chunk_mca(EXTERNAL_STREAM_FLAG | 2, &[]);
    with_temp_mca("mcc_zlib", &mca_zlib, |dir, path| {
        std::fs::write(dir.join("c.0.0.mcc"), &zlib_bytes).unwrap();
        let mut region = RegionFile::open(path).unwrap();
        let decoded = region
            .read_chunk_decompressed(0, 0)
            .unwrap()
            .expect("external zlib chunk should be present");
        assert_eq!(decoded, payload_zlib);
    });

    let payload_lz4 = b"external lz4 mcc payload".repeat(20);
    let lz4_bytes = crate::format::lz4::test_helpers::encode_raw_lz4_stream(&payload_lz4);
    let mca_lz4 = build_single_chunk_mca(EXTERNAL_STREAM_FLAG | 4, &[]);
    with_temp_mca("mcc_lz4", &mca_lz4, |dir, path| {
        std::fs::write(dir.join("c.0.0.mcc"), &lz4_bytes).unwrap();
        let mut region = RegionFile::open(path).unwrap();
        let decoded = region
            .read_chunk_decompressed(0, 0)
            .unwrap()
            .expect("external lz4 chunk should be present");
        assert_eq!(decoded, payload_lz4);
    });
}

#[test]
fn test_region_file_missing_external_mcc_returns_err() {
    let mca = build_single_chunk_mca(EXTERNAL_STREAM_FLAG | 2, &[]);
    with_temp_mca("mcc_missing", &mca, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let result = region.read_chunk_decompressed(0, 0);
        assert!(
            matches!(result, Err(SaveError::InvalidChunkData(_))),
            "Expected InvalidChunkData for missing .mcc, got: {result:?}"
        );
    });
}

#[test]
fn test_region_location_pointing_past_eof_returns_err() {
    let mut bytes = vec![0u8; SECTOR_SIZE * 3];
    bytes[0..3].copy_from_slice(&[0, 0, 100]);
    bytes[3] = 1;

    with_temp_mca("past_eof", &bytes, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let result = region.read_chunk_decompressed(0, 0);
        assert!(
            matches!(result, Err(SaveError::InvalidRegionHeader(_))),
            "Expected InvalidRegionHeader, got: {result:?}"
        );
    });
}

#[test]
fn test_region_location_invalid_low_sector_offset_returns_err() {
    let mut bytes = vec![0u8; SECTOR_SIZE * 3];
    bytes[0..3].copy_from_slice(&[0, 0, 1]);
    bytes[3] = 1;

    with_temp_mca("low_sector", &bytes, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let result = region.read_chunk_decompressed(0, 0);
        assert!(
            matches!(result, Err(SaveError::InvalidRegionHeader(_))),
            "Expected InvalidRegionHeader, got: {result:?}"
        );
    });
}

#[test]
fn test_region_chunk_length_exceeding_sector_capacity_returns_err() {
    let mut bytes = vec![0u8; SECTOR_SIZE * 3];
    bytes[0..3].copy_from_slice(&[0, 0, 2]);
    bytes[3] = 1;
    let data_offset = SECTOR_SIZE * 2;
    bytes[data_offset..data_offset + 4].copy_from_slice(&0x7FFF_FFFFu32.to_be_bytes());

    with_temp_mca("huge_len", &bytes, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let result = region.read_chunk_decompressed(0, 0);
        assert!(
            matches!(result, Err(SaveError::InvalidChunkData(_))),
            "Expected InvalidChunkData, got: {result:?}"
        );
    });
}

#[test]
fn test_region_decompressed_gzip_exceeding_cap_returns_err() {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    let bomb_payload = vec![0u8; 65 * 1024 * 1024];
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&bomb_payload).unwrap();
    let compressed = encoder.finish().unwrap();

    let mca = build_single_chunk_mca(1, &compressed);
    with_temp_mca("gz_bomb", &mca, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let result = region.read_chunk_decompressed(0, 0);
        assert!(
            matches!(result, Err(SaveError::DecompressionFailed(_))),
            "Expected DecompressionFailed, got: {result:?}"
        );
    });
}

#[test]
fn test_region_decompressed_zlib_exceeding_cap_returns_err() {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    let bomb_payload = vec![0u8; 65 * 1024 * 1024];
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&bomb_payload).unwrap();
    let compressed = encoder.finish().unwrap();

    let mca = build_single_chunk_mca(2, &compressed);
    with_temp_mca("zlib_bomb", &mca, |_, path| {
        let mut region = RegionFile::open(path).unwrap();
        let result = region.read_chunk_decompressed(0, 0);
        assert!(
            matches!(result, Err(SaveError::DecompressionFailed(_))),
            "Expected DecompressionFailed, got: {result:?}"
        );
    });
}

#[test]
fn test_malformed_location_table_file_too_small_returns_err() {
    with_temp_mca("too_small", &[0u8; 100], |_, path| {
        let result = RegionFile::open(path);
        assert!(
            matches!(result, Err(SaveError::InvalidRegionHeader(_))),
            "Expected InvalidRegionHeader, got: {result:?}"
        );
    });
}
