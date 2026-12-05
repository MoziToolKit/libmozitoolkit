use super::test_helpers::*;
use super::*;

#[test]
fn test_xxh32_reference_vectors() {
    // Standard XXH32 reference vectors (verified against net.jpountz.xxhash.XXHash32)
    assert_eq!(xxh32(b"", 0), 0x02CC_5D05);
    assert_eq!(xxh32(b"abc", 0), 0x32D1_53FF);
    assert_eq!(
        xxh32(b"Nobody inspects the spammish repetition", 0),
        0xE229_3B2F
    );
    assert_eq!(
        xxh32(b"Nobody inspects the spammish repetition", 0x9747_B28C),
        0x70B9_1719
    );
}

#[test]
fn test_lz4_java_interop_fixture() {
    // Bytes emitted directly by net.jpountz.lz4.LZ4BlockOutputStream (lz4-java 1.8.0)
    const HEX: &str = "4c5a34426c6f636b263900000068010000024a6205ff0d4d696e656372616674204c5a342072657065617420746573743a204101000cdf2068656c6c6f20776f726c64214800ff09506f726c64214c5a34426c6f636b16000000000000000000000000";
    let bytes: Vec<u8> = (0..HEX.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&HEX[i..i + 2], 16).unwrap())
        .collect();
    let expected =
        b"Minecraft LZ4 repeat test: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA hello world!".repeat(5);
    let decoded = decompress_lz4_block_stream(&bytes, 1024).unwrap();
    assert_eq!(decoded, expected);
}

#[test]
fn test_lz4_raw_block_and_end_marker() {
    let payload = b"Hello, Minecraft LZ4 world!";
    let stream = encode_raw_lz4_stream(payload);
    let decoded = decompress_lz4_block_stream(&stream, 1024).unwrap();
    assert_eq!(decoded, payload);

    // Empty payload (terminator only) decodes to empty Vec
    let empty_stream = encode_raw_lz4_stream(&[]);
    let decoded_empty = decompress_lz4_block_stream(&empty_stream, 1024).unwrap();
    assert!(decoded_empty.is_empty());
}

#[test]
fn test_lz4_compressed_block_rle_backref_and_extended_length() {
    // Construct raw LZ4 payload encoding:
    // 1) 17 literals: b"ABCDEFGHIJKLMNOPQ" (lit_len = 15 + 2)
    //    followed by RLE match of offset=1, match_len = 4 + 15 + 1 = 20 -> 20 x 'Q'
    // 2) trailing 3 literals: b"XYZ" (last sequence, no match)
    let mut expected = b"ABCDEFGHIJKLMNOPQ".to_vec();
    expected.extend(std::iter::repeat_n(b'Q', 20));
    expected.extend_from_slice(b"XYZ");

    let mut compressed = Vec::new();
    // Token 1: lit=15 (extended), match=15 (extended -> 4+15+1 = 20)
    compressed.push(0xFF);
    compressed.push(2); // 15 + 2 = 17 literals
    compressed.extend_from_slice(b"ABCDEFGHIJKLMNOPQ");
    compressed.extend_from_slice(&1u16.to_le_bytes()); // offset = 1 (overlapping RLE)
    compressed.push(1); // 4 + 15 + 1 = 20 match bytes
                        // Token 2 (final sequence): lit=3, match=0
    compressed.push(0x30);
    compressed.extend_from_slice(b"XYZ");

    let mut stream = Vec::new();
    append_block(&mut stream, METHOD_LZ4 | 0x06, &compressed, &expected);
    append_terminator(&mut stream, 0x06);

    let decoded = decompress_lz4_block_stream(&stream, 1024).unwrap();
    assert_eq!(decoded, expected);
}

#[test]
fn test_lz4_multi_block_stream() {
    let part1 = b"first block payload with enough bytes ";
    let mut part2_expected = b"ABCD".to_vec();
    part2_expected.extend_from_slice(b"ABCDABCD"); // 8 bytes via back-reference offset=4, match=8

    let mut part2_compressed = Vec::new();
    // Token: lit=4, match=8-4=4 -> 0x44
    part2_compressed.push(0x44);
    part2_compressed.extend_from_slice(b"ABCD");
    part2_compressed.extend_from_slice(&4u16.to_le_bytes());
    // Last sequence: empty literal? No, in LZ4 every block ends after literals if s == len;
    // or wait: if last sequence has a match, `s` reached `src.len()`? No, after match we loop,
    // Wait: in LZ4 a block's last 5 bytes MUST be literals (spec requires last sequence has no match),
    // let's append a final literal token for b"!" so it's strictly valid LZ4.
    part2_expected.push(b'!');
    part2_compressed.push(0x10);
    part2_compressed.push(b'!');

    let mut stream = Vec::new();
    append_block(&mut stream, METHOD_RAW | 0x06, part1, part1);
    append_block(
        &mut stream,
        METHOD_LZ4 | 0x06,
        &part2_compressed,
        &part2_expected,
    );
    append_terminator(&mut stream, 0x06);

    let decoded = decompress_lz4_block_stream(&stream, 4096).unwrap();
    let mut expected = part1.to_vec();
    expected.extend_from_slice(&part2_expected);
    assert_eq!(decoded, expected);
}

#[test]
fn test_lz4_error_cases() {
    // 1. Invalid magic
    let mut bad_magic = encode_raw_lz4_stream(b"hello");
    bad_magic[0] = b'X';
    assert!(matches!(
        decompress_lz4_block_stream(&bad_magic, 1024),
        Err(SaveError::DecompressionFailed(_))
    ));

    // 2. Invalid checksum
    let mut bad_crc = encode_raw_lz4_stream(b"hello");
    bad_crc[17] ^= 0x01;
    assert!(matches!(
        decompress_lz4_block_stream(&bad_crc, 1024),
        Err(SaveError::DecompressionFailed(_))
    ));

    // 3. Truncated stream
    let valid = encode_raw_lz4_stream(b"hello world");
    assert!(matches!(
        decompress_lz4_block_stream(&valid[..valid.len() - 25], 1024),
        Err(SaveError::DecompressionFailed(_))
    ));

    // 4. Decompression bomb exceeding max_output_size
    // Encode a 128-byte RLE block using ~8 compressed bytes, cap at 64 bytes
    let bomb_raw = vec![b'A'; 128];
    let mut bomb_comp = Vec::new();
    bomb_comp.push(0x1F); // 1 lit, match = 15 + extra
    bomb_comp.push(b'A');
    bomb_comp.extend_from_slice(&1u16.to_le_bytes());
    bomb_comp.push(126 - 4 - 15); // match = 126
    bomb_comp.push(0x10); // 1 trailing literal
    bomb_comp.push(b'A');

    let mut bomb_stream = Vec::new();
    append_block(&mut bomb_stream, METHOD_LZ4 | 0x06, &bomb_comp, &bomb_raw);
    append_terminator(&mut bomb_stream, 0x06);

    // First verify it decodes when cap is sufficient
    assert_eq!(
        decompress_lz4_block_stream(&bomb_stream, 256).unwrap(),
        bomb_raw
    );
    // Then verify cap rejects it
    assert!(matches!(
        decompress_lz4_block_stream(&bomb_stream, 64),
        Err(SaveError::DecompressionFailed(_))
    ));
}
