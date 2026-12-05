use std::io::Cursor;
use std::path::Path;

use super::file::replace_file;
use super::*;

#[test]
fn test_chunk_and_toc_alignment() {
    let mut cursor = Cursor::new(Vec::new());
    let mut writer =
        MtkPackageWriter::new(&mut cursor, PackageProfile::AssetCache, [0xAA; 16]).unwrap();

    writer
        .add_chunk(
            *b"TEST",
            "test/1",
            b"hello world",
            &ChunkWriteOptions::raw(),
        )
        .unwrap();
    writer
        .add_chunk(
            *b"TEST",
            "test/2",
            b"another chunk with odd length: 12345",
            &ChunkWriteOptions::zstd_fast(),
        )
        .unwrap();

    for entry in &writer.toc.entries {
        assert_eq!(
            entry.offset % 64,
            0,
            "Entry {} offset {} not 64-byte aligned",
            entry.identifier,
            entry.offset
        );
    }

    let header = writer.finish().unwrap();
    assert_eq!(header.toc_offset % 64, 0);
}

#[test]
fn test_replace_file_non_existent_does_not_panic() {
    let temp = Path::new("/non/existent/path/temp.tmp");
    let dest = Path::new("/non/existent/path/dest.bin");
    let res = replace_file(temp, dest);
    assert!(res.is_err());
}

#[test]
fn test_write_chunk_with_raw_and_zstd_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let pkg_path = dir.path().join("stream_test.mtkcache");
    let raw_payload = b"streaming raw payload 0123456789".repeat(64);
    let zstd_payload = b"streaming zstd payload repeated text ".repeat(256);

    let mut writer =
        MtkPackageFileWriter::create(&pkg_path, PackageProfile::AssetCache, [0x55; 16]).unwrap();

    writer
        .write_chunk_with::<_, PackageError>(
            *b"ATLS",
            "stream/raw",
            &ChunkWriteOptions::raw(),
            |sink| {
                sink.write_all(&raw_payload)?;
                Ok(())
            },
        )
        .unwrap();

    writer
        .write_chunk_with::<_, PackageError>(
            *b"MODL",
            "stream/zstd",
            &ChunkWriteOptions::zstd_fast(),
            |sink| {
                sink.write_all(&zstd_payload)?;
                Ok(())
            },
        )
        .unwrap();

    let header = writer.finish().unwrap();
    assert_eq!(header.chunk_count, 2);

    let reader = crate::MtkPackageReader::open_file(&pkg_path).unwrap();
    assert_eq!(
        reader.read_chunk_decompressed("stream/raw").unwrap(),
        raw_payload
    );
    assert_eq!(
        reader.read_chunk_decompressed("stream/zstd").unwrap(),
        zstd_payload
    );
}
