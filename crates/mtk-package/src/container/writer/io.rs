use std::io::Write;

use crate::error::{PackageError, PackageResult};

#[cfg(not(target_arch = "wasm32"))]
pub(super) struct CountingWriter<W> {
    pub(super) inner: W,
    pub(super) bytes_written: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl<W> CountingWriter<W> {
    pub(super) fn new(inner: W) -> Self {
        Self {
            inner,
            bytes_written: 0,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes_written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub(super) struct HashingLimitedWriter<'a, W> {
    inner: W,
    identifier: &'a str,
    limit: u64,
    bytes_written: u64,
    hasher: crc32fast::Hasher,
    overflowed: bool,
}

impl<'a, W: Write> HashingLimitedWriter<'a, W> {
    pub(super) fn new(inner: W, identifier: &'a str, limit: u64) -> Self {
        Self {
            inner,
            identifier,
            limit,
            bytes_written: 0,
            hasher: crc32fast::Hasher::new(),
            overflowed: false,
        }
    }

    fn check_limit(&self) -> PackageResult<()> {
        if self.overflowed || self.bytes_written > self.limit {
            return Err(PackageError::ChunkTooLarge {
                identifier: self.identifier.to_string(),
                size: self.bytes_written,
                limit: self.limit,
            });
        }
        Ok(())
    }

    pub(super) fn finish(self) -> PackageResult<(u64, u64)> {
        self.check_limit()?;
        Ok((self.bytes_written, self.hasher.finalize() as u64))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn into_parts(self) -> PackageResult<(u64, u64, W)> {
        self.check_limit()?;
        Ok((
            self.bytes_written,
            self.hasher.finalize() as u64,
            self.inner,
        ))
    }
}

impl<W: Write> Write for HashingLimitedWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let next = self.bytes_written.saturating_add(buf.len() as u64);
        if next > self.limit {
            self.bytes_written = next;
            self.overflowed = true;
            return Err(std::io::Error::other(format!(
                "chunk '{}' exceeds max decompressed size {}",
                self.identifier, self.limit
            )));
        }
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.bytes_written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
