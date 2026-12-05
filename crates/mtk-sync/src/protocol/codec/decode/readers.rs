use xxhash_rust::xxh64::Xxh64;

use crate::protocol::error::ProtocolError;
use crate::protocol::packet::DeltaChangeEntry;

/// Computes the xxHash64 checksum for delta batch payload.
pub fn compute_delta_batch_hash(changes: &[DeltaChangeEntry]) -> u64 {
    let mut hasher = Xxh64::new(0);
    for entry in changes {
        hasher.update(&entry.rel_pos.x.to_le_bytes());
        hasher.update(&entry.rel_pos.y.to_le_bytes());
        hasher.update(&entry.rel_pos.z.to_le_bytes());
        hasher.update(&entry.state_id.to_le_bytes());
    }
    hasher.digest()
}

#[inline]
pub(crate) fn read_array<const N: usize>(
    buf: &[u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<[u8; N], ProtocolError> {
    let end = offset
        .checked_add(N)
        .ok_or(ProtocolError::TruncatedPayload { field })?;
    let slice = buf
        .get(*offset..end)
        .ok_or(ProtocolError::TruncatedPayload { field })?;
    *offset = end;
    slice
        .try_into()
        .map_err(|_| ProtocolError::TruncatedPayload { field })
}

#[inline]
pub(crate) fn read_slice<'a>(
    buf: &'a [u8],
    offset: &mut usize,
    len: usize,
    field: &'static str,
) -> Result<&'a [u8], ProtocolError> {
    let end = offset
        .checked_add(len)
        .ok_or(ProtocolError::TruncatedPayload { field })?;
    let slice = buf
        .get(*offset..end)
        .ok_or(ProtocolError::TruncatedPayload { field })?;
    *offset = end;
    Ok(slice)
}

#[inline]
pub(crate) fn read_u8(
    buf: &[u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<u8, ProtocolError> {
    if *offset >= buf.len() {
        return Err(ProtocolError::TruncatedPayload { field });
    }
    let val = buf[*offset];
    *offset += 1;
    Ok(val)
}

#[inline]
pub(crate) fn read_u16_le(
    buf: &[u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<u16, ProtocolError> {
    read_array::<2>(buf, offset, field).map(u16::from_le_bytes)
}

#[inline]
pub(crate) fn read_i32_le(
    buf: &[u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<i32, ProtocolError> {
    read_array::<4>(buf, offset, field).map(i32::from_le_bytes)
}

#[inline]
pub(crate) fn read_u32_le(
    buf: &[u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<u32, ProtocolError> {
    read_array::<4>(buf, offset, field).map(u32::from_le_bytes)
}

#[inline]
pub(crate) fn read_u64_le(
    buf: &[u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<u64, ProtocolError> {
    read_array::<8>(buf, offset, field).map(u64::from_le_bytes)
}

/// Helper to read a little-endian u16-length prefixed UTF-8 string.
pub(crate) fn read_str<'a>(
    buf: &'a [u8],
    offset: &mut usize,
    field: &'static str,
) -> Result<&'a str, ProtocolError> {
    let len = read_u16_le(buf, offset, field)? as usize;
    let slice = read_slice(buf, offset, len, field)?;
    std::str::from_utf8(slice).map_err(|e| ProtocolError::Utf8Error {
        field,
        detail: e.to_string(),
    })
}
