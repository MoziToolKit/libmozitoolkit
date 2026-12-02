use super::*;

#[test]
fn test_list_huge_length_returns_err_immediately() {
    let all_types = [
        TAG_BYTE,
        TAG_SHORT,
        TAG_INT,
        TAG_LONG,
        TAG_FLOAT,
        TAG_DOUBLE,
        TAG_BYTE_ARRAY,
        TAG_STRING,
        TAG_LIST,
        TAG_COMPOUND,
        TAG_INT_ARRAY,
        TAG_LONG_ARRAY,
    ];

    for &item_type in &all_types {
        let mut payload = Vec::new();
        payload.push(item_type);
        payload.extend_from_slice(&0x7FFF_FFFFi32.to_be_bytes());
        payload.extend_from_slice(&[1, 2, 3]);

        let mut reader = SliceReader::new(&payload);
        let result = read_tag_payload(&mut reader, TAG_LIST, 0);
        assert!(
            matches!(result, Err(NbtError::InvalidData(_))),
            "item_type {item_type} did not return InvalidData"
        );
    }
}

#[test]
fn test_negative_list_length_returns_err() {
    let mut payload = Vec::new();
    payload.push(TAG_INT);
    payload.extend_from_slice(&(-1i32).to_be_bytes());

    let mut reader = SliceReader::new(&payload);
    let result = read_tag_payload(&mut reader, TAG_LIST, 0);
    assert!(matches!(result, Err(NbtError::InvalidData(_))));
}

#[test]
fn test_truncated_string_length_returns_err() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&500u16.to_be_bytes());
    payload.extend_from_slice(b"short");

    let mut reader = SliceReader::new(&payload);
    let result = reader.read_str();
    assert!(matches!(result, Err(NbtError::InvalidData(_))));
}

#[test]
fn test_truncated_byte_array_length_returns_err() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&1000i32.to_be_bytes());
    payload.extend_from_slice(&[1, 2, 3]);

    let mut reader = SliceReader::new(&payload);
    let result = read_tag_payload(&mut reader, TAG_BYTE_ARRAY, 0);
    assert!(matches!(result, Err(NbtError::InvalidData(_))));
}

#[test]
fn test_truncated_int_and_long_array_returns_err() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&100i32.to_be_bytes());
    payload.extend_from_slice(&[1, 2, 3, 4]);

    let mut reader = SliceReader::new(&payload);
    let result = read_tag_payload(&mut reader, TAG_INT_ARRAY, 0);
    assert!(matches!(result, Err(NbtError::InvalidData(_))));

    let mut payload2 = Vec::new();
    payload2.extend_from_slice(&100i32.to_be_bytes());
    payload2.extend_from_slice(&[1, 2, 3, 4]);

    let mut reader2 = SliceReader::new(&payload2);
    let result2 = read_tag_payload(&mut reader2, TAG_LONG_ARRAY, 0);
    assert!(matches!(result2, Err(NbtError::InvalidData(_))));
}

#[test]
fn test_negative_array_lengths_return_err() {
    for &tag in &[TAG_BYTE_ARRAY, TAG_INT_ARRAY, TAG_LONG_ARRAY] {
        let mut payload = Vec::new();
        payload.extend_from_slice(&(-5i32).to_be_bytes());

        let mut reader = SliceReader::new(&payload);
        let result = read_tag_payload(&mut reader, tag, 0);
        assert!(matches!(result, Err(NbtError::InvalidData(_))));
    }
}

#[test]
fn test_checked_cursor_math_avoids_overflow() {
    let buf = [1u8, 2, 3];
    let mut reader = SliceReader::new(&buf);
    let result = reader.read_exact(usize::MAX);
    assert!(matches!(result, Err(NbtError::UnexpectedEof)));
}
