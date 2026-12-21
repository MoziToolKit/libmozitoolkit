//! Streaming package builder and writer.

mod file;
mod io;
#[cfg(test)]
mod tests;

pub use file::MtkPackageFileWriter;
#[cfg(not(target_arch = "wasm32"))]
use io::CountingWriter;
use io::HashingLimitedWriter;

use std::borrow::Cow;
use std::io::{Seek, SeekFrom, Write};

use super::header::{CompressionType, PackageHeader, PackageProfile, HEADER_SIZE};
use super::toc::{ChunkEntry, TableOfContents, MAX_DECOMPRESSED_CHUNK_SIZE};
use crate::error::{PackageError, PackageResult};

/// Chunk compression and serialization options.
#[derive(Debug, Clone)]
pub struct ChunkWriteOptions {
    pub(crate) compression: CompressionType,
    pub zstd_level: i32,
}

impl Default for ChunkWriteOptions {
    fn default() -> Self {
        Self {
            compression: CompressionType::Zstd,
            zstd_level: 3,
        }
    }
}

impl ChunkWriteOptions {
    /// No compression (recommended for PNG/JPEG images).
    pub fn raw() -> Self {
        Self {
            compression: CompressionType::None,
            zstd_level: 0,
        }
    }

    /// Fast Zstd compression (level 3, default).
    pub fn zstd_fast() -> Self {
        Self {
            compression: CompressionType::Zstd,
            zstd_level: 3,
        }
    }
}

/// Streaming writer for MTK binary package files.
pub struct MtkPackageWriter<W: Write + Seek> {
    writer: W,
    header: PackageHeader,
    toc: TableOfContents,
    current_offset: u64,
}

impl<W: Write + Seek> MtkPackageWriter<W> {
    /// Creates a new package writer from a seekable stream.
    pub fn new(
        mut writer: W,
        profile: PackageProfile,
        fingerprint: [u8; 16],
    ) -> PackageResult<Self> {
        let epoch_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let header = match profile {
            PackageProfile::AssetCache => PackageHeader::new_asset_cache(fingerprint, epoch_now),
            PackageProfile::SceneInterchange => {
                PackageHeader::new_scene_interchange(fingerprint, epoch_now)
            }
        };

        // Write placeholder for 64-byte header
        let placeholder = [0u8; HEADER_SIZE];
        writer.write_all(&placeholder)?;

        Ok(Self {
            writer,
            header,
            toc: TableOfContents::new(),
            current_offset: HEADER_SIZE as u64,
        })
    }

    fn validate_chunk_id(&self, id: &str) -> PackageResult<()> {
        if id.is_empty() {
            return Err(PackageError::InvalidToc(
                "Chunk identifier cannot be empty".to_string(),
            ));
        }
        if id.len() > u16::MAX as usize {
            return Err(PackageError::InvalidToc(format!(
                "Chunk identifier length {} exceeds maximum u16 length",
                id.len()
            )));
        }
        if self.toc.get_by_identifier(id).is_some() {
            return Err(PackageError::InvalidToc(format!(
                "Duplicate chunk identifier: '{id}'"
            )));
        }
        Ok(())
    }

    /// Adds a chunk to the package. All chunks are automatically aligned to 64-byte boundaries.
    pub fn add_chunk(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        decompressed_data: &[u8],
        options: &ChunkWriteOptions,
    ) -> PackageResult<()> {
        let id = identifier.into();
        self.validate_chunk_id(&id)?;
        let decompressed_size = decompressed_data.len() as u64;
        if decompressed_size > MAX_DECOMPRESSED_CHUNK_SIZE {
            return Err(PackageError::ChunkTooLarge {
                identifier: id,
                size: decompressed_size,
                limit: MAX_DECOMPRESSED_CHUNK_SIZE,
            });
        }

        // 1. Ensure 64-byte alignment
        let remainder = self.current_offset % 64;
        if remainder != 0 {
            let padding_needed = (64 - remainder) as usize;
            let padding = vec![0u8; padding_needed];
            self.writer.write_all(&padding)?;
            self.current_offset += padding_needed as u64;
        }

        let chunk_start_offset = self.current_offset;

        // 2. Compute CRC32 checksum on decompressed payload
        let checksum = crc32fast::hash(decompressed_data) as u64;

        // 3. Compress data according to options
        let (payload, actual_compression): (Cow<'_, [u8]>, CompressionType) =
            match options.compression {
                CompressionType::None => (Cow::Borrowed(decompressed_data), CompressionType::None),
                CompressionType::Zstd => {
                    let compressed =
                        super::codec::compress_zstd(decompressed_data, options.zstd_level, &id)?;
                    // If compressed size is larger than uncompressed, fallback to raw
                    if compressed.len() >= decompressed_data.len() {
                        (Cow::Borrowed(decompressed_data), CompressionType::None)
                    } else {
                        (Cow::Owned(compressed), CompressionType::Zstd)
                    }
                }
            };

        let compressed_size = payload.len() as u64;

        // 4. Write payload
        self.writer.write_all(&payload)?;
        self.current_offset += compressed_size;

        // 5. Record TOC entry
        self.toc.add_entry(ChunkEntry {
            chunk_type,
            offset: chunk_start_offset,
            compressed_size,
            decompressed_size,
            compression: actual_compression,
            reserved: [0; 7],
            checksum,
            identifier: id,
        });

        Ok(())
    }

    /// Streams a chunk directly into the package without materializing the full payload in memory.
    ///
    /// The closure `f` writes uncompressed bytes to the provided sink, which incrementally
    /// computes CRC32, enforces `MAX_DECOMPRESSED_CHUNK_SIZE`, and writes directly to the
    /// underlying stream (raw or through a streaming Zstd encoder).
    pub fn write_chunk_with<F, E>(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        options: &ChunkWriteOptions,
        f: F,
    ) -> Result<(), E>
    where
        F: FnOnce(&mut dyn Write) -> Result<(), E>,
        E: From<PackageError>,
    {
        let id = identifier.into();
        self.validate_chunk_id(&id)?;

        // 1. Ensure 64-byte alignment
        let remainder = self.current_offset % 64;
        if remainder != 0 {
            let padding_needed = (64 - remainder) as usize;
            let padding = [0u8; 64];
            self.writer
                .write_all(&padding[..padding_needed])
                .map_err(PackageError::from)?;
            self.current_offset += padding_needed as u64;
        }

        let chunk_start_offset = self.current_offset;

        let (compressed_size, decompressed_size, checksum, actual_compression) = match options
            .compression
        {
            CompressionType::None => {
                let mut sink =
                    HashingLimitedWriter::new(&mut self.writer, &id, MAX_DECOMPRESSED_CHUNK_SIZE);
                f(&mut sink)?;
                let (bytes_written, crc) = sink.finish()?;
                (bytes_written, bytes_written, crc, CompressionType::None)
            }
            CompressionType::Zstd => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let counting = CountingWriter::new(&mut self.writer);
                    let encoder =
                        zstd::Encoder::new(counting, options.zstd_level).map_err(|e| {
                            PackageError::CompressionFailed {
                                identifier: id.clone(),
                                source: e,
                            }
                        })?;
                    let mut sink =
                        HashingLimitedWriter::new(encoder, &id, MAX_DECOMPRESSED_CHUNK_SIZE);
                    f(&mut sink)?;
                    let (decompressed_size, crc, encoder) = sink.into_parts()?;
                    let counting =
                        encoder
                            .finish()
                            .map_err(|e| PackageError::CompressionFailed {
                                identifier: id.clone(),
                                source: e,
                            })?;
                    (
                        counting.bytes_written,
                        decompressed_size,
                        crc,
                        CompressionType::Zstd,
                    )
                }
                #[cfg(target_arch = "wasm32")]
                {
                    return Err(PackageError::CompressionFailed {
                        identifier: id,
                        source: std::io::Error::new(
                            std::io::ErrorKind::Unsupported,
                            "Zstd compression is not supported on wasm32",
                        ),
                    }
                    .into());
                }
            }
        };

        self.current_offset += compressed_size;
        self.toc.add_entry(ChunkEntry {
            chunk_type,
            offset: chunk_start_offset,
            compressed_size,
            decompressed_size,
            compression: actual_compression,
            reserved: [0; 7],
            checksum,
            identifier: id,
        });

        Ok(())
    }

    /// Appends string data as a chunk (encoded as UTF-8).
    pub fn add_str_chunk(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        str_data: &str,
        options: &ChunkWriteOptions,
    ) -> PackageResult<()> {
        self.add_chunk(chunk_type, identifier, str_data.as_bytes(), options)
    }

    /// Appends JSON-serializable data as a chunk.
    pub fn add_json_chunk<T: serde::Serialize>(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        value: &T,
        options: &ChunkWriteOptions,
    ) -> PackageResult<()> {
        let json_bytes =
            serde_json::to_vec(value).map_err(|e| PackageError::Serialization(e.to_string()))?;
        self.add_chunk(chunk_type, identifier, &json_bytes, options)
    }

    /// Finalizes the package: writes TOC, updates and writes final 64-byte header.
    pub fn finish(mut self) -> PackageResult<PackageHeader> {
        // 1. Align TOC to 64-byte boundary
        let remainder = self.current_offset % 64;
        if remainder != 0 {
            let padding_needed = (64 - remainder) as usize;
            let padding = vec![0u8; padding_needed];
            self.writer.write_all(&padding)?;
            self.current_offset += padding_needed as u64;
        }

        let toc_offset = self.current_offset;

        // 2. Encode TOC (Zstd compressed if flag is set)
        let toc_bytes = if self.header.flags.is_toc_zstd() {
            self.toc.encode_zstd(3)?
        } else {
            self.toc.encode_bytes()?
        };

        let toc_length = toc_bytes.len() as u64;
        self.writer.write_all(&toc_bytes)?;
        self.current_offset += toc_length;

        // 3. Update header fields
        self.header.toc_offset = toc_offset;
        self.header.toc_length = toc_length;
        self.header.chunk_count = self.toc.entries.len() as u32;

        // 4. Seek to 0 and write finalized 64-byte header
        self.writer.seek(SeekFrom::Start(0))?;
        let header_bytes = self.header.to_bytes();
        self.writer.write_all(&header_bytes)?;
        self.writer.flush()?;

        Ok(self.header)
    }
}
