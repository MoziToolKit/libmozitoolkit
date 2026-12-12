use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::{GzDecoder, ZlibDecoder};

use crate::error::SaveError;

/// Number of chunks along one axis of a 32x32 Anvil region file.
pub(crate) const REGION_CHUNKS_AXIS: usize = 32;
/// Total number of chunks in a single region file (32 * 32 = 1024).
pub(crate) const REGION_TOTAL_CHUNKS: usize = REGION_CHUNKS_AXIS * REGION_CHUNKS_AXIS;
/// Size of the Anvil location header in bytes (1024 entries * 4 bytes = 4096).
pub(crate) const REGION_HEADER_SIZE: usize = 4096;
/// Size of one Anvil sector in bytes (4 KiB).
pub(crate) const SECTOR_SIZE: usize = 4096;
/// Maximum allowed size of decompressed chunk data (64 MiB).
pub(crate) const MAX_DECOMPRESSED_CHUNK_SIZE: usize = 64 * 1024 * 1024;
/// Compression byte bitflag indicating the chunk payload is stored in an external `.mcc` file.
const EXTERNAL_STREAM_FLAG: u8 = 0x80;

/// Location entry inside an Anvil region file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChunkLocation {
    /// Offset in 4 KiB sectors from the start of the file.
    pub sector_offset: u32,
    /// Number of 4 KiB sectors allocated for this chunk.
    pub sector_count: u8,
}

impl ChunkLocation {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.sector_offset == 0 || self.sector_count == 0
    }

    #[inline]
    pub fn file_offset(&self) -> u64 {
        (self.sector_offset as u64) * (SECTOR_SIZE as u64)
    }
}

/// Raw compressed chunk payload read from an Anvil `.mca` sector or `.mcc` sidecar.
#[derive(Debug)]
pub(crate) struct RawCompressedChunk {
    pub comp_type: u8,
    pub data: Vec<u8>,
}

/// Source for optional `.mcc` external oversized chunk streams.
#[derive(Debug)]
pub(crate) enum ExternalChunkSource<'a> {
    Dir(PathBuf),
    Memory(&'a HashMap<(i32, i32), Vec<u8>>),
}

/// Anvil MCA region reader with direct sector seeking and zero unneeded decompression.
#[derive(Debug)]
pub(crate) struct RegionFile<'a, R: Read + Seek> {
    external: ExternalChunkSource<'a>,
    reader: R,
    stream_len: u64,
    locations: [ChunkLocation; REGION_TOTAL_CHUNKS],
}

impl RegionFile<'static, File> {
    /// Opens an Anvil `.mca` region file on disk and loads its 4096-byte chunk location header.
    pub(crate) fn open(path: &Path) -> Result<Self, SaveError> {
        let file = File::open(path)?;
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let label = path.display().to_string();
        Self::from_reader(file, &label, ExternalChunkSource::Dir(dir))
    }
}

impl<'a> RegionFile<'a, Cursor<&'a [u8]>> {
    /// Opens an Anvil `.mca` region from an in-memory byte slice and optional `.mcc` lookup map.
    pub(crate) fn from_bytes(
        bytes: &'a [u8],
        label: &str,
        external_chunks: &'a HashMap<(i32, i32), Vec<u8>>,
    ) -> Result<Self, SaveError> {
        Self::from_reader(
            Cursor::new(bytes),
            label,
            ExternalChunkSource::Memory(external_chunks),
        )
    }
}

impl<'a, R: Read + Seek> RegionFile<'a, R> {
    fn from_reader(
        mut reader: R,
        label: &str,
        external: ExternalChunkSource<'a>,
    ) -> Result<Self, SaveError> {
        let stream_len = reader.seek(SeekFrom::End(0))?;
        if stream_len < REGION_HEADER_SIZE as u64 {
            return Err(SaveError::InvalidRegionHeader(format!(
                "Region {label} size ({stream_len} bytes) is smaller than header size ({REGION_HEADER_SIZE} bytes)"
            )));
        }
        reader.seek(SeekFrom::Start(0))?;

        let mut header = [0u8; REGION_HEADER_SIZE];
        reader.read_exact(&mut header).map_err(|e| {
            SaveError::InvalidRegionHeader(format!("Header read failed for {label}: {e}"))
        })?;

        let mut locations = [ChunkLocation {
            sector_offset: 0,
            sector_count: 0,
        }; REGION_TOTAL_CHUNKS];
        for i in 0..REGION_TOTAL_CHUNKS {
            let offset_idx = i * 4;
            let sector_offset = ((header[offset_idx] as u32) << 16)
                | ((header[offset_idx + 1] as u32) << 8)
                | (header[offset_idx + 2] as u32);
            let sector_count = header[offset_idx + 3];
            locations[i] = ChunkLocation {
                sector_offset,
                sector_count,
            };
        }

        Ok(Self {
            external,
            reader,
            stream_len,
            locations,
        })
    }

    /// Computes the linear chunk index (0..1024) within a region from world chunk coordinates.
    #[inline]
    pub(crate) fn chunk_index(chunk_x: i32, chunk_z: i32) -> usize {
        let rel_x = chunk_x.rem_euclid(REGION_CHUNKS_AXIS as i32) as usize;
        let rel_z = chunk_z.rem_euclid(REGION_CHUNKS_AXIS as i32) as usize;
        rel_x + rel_z * REGION_CHUNKS_AXIS
    }

    /// Checks if a chunk at world chunk coordinates `(chunk_x, chunk_z)` exists in this region.
    #[inline]
    pub(crate) fn has_chunk(&self, chunk_x: i32, chunk_z: i32) -> bool {
        let idx = Self::chunk_index(chunk_x, chunk_z);
        !self.locations[idx].is_empty()
    }

    /// Gets the chunk location entry for world chunk coordinates `(chunk_x, chunk_z)`.
    #[inline]
    pub(crate) fn chunk_location(&self, chunk_x: i32, chunk_z: i32) -> ChunkLocation {
        let idx = Self::chunk_index(chunk_x, chunk_z);
        self.locations[idx]
    }

    /// Reads the raw compressed payload for world chunk `(chunk_x, chunk_z)` without decompressing.
    ///
    /// Returns `Ok(None)` if the chunk is not generated or empty.
    pub(crate) fn read_chunk_raw(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<Option<RawCompressedChunk>, SaveError> {
        let loc = self.chunk_location(chunk_x, chunk_z);
        if loc.is_empty() {
            return Ok(None);
        }

        if loc.sector_offset < 2 {
            return Err(SaveError::InvalidRegionHeader(format!(
                "Chunk ({chunk_x}, {chunk_z}) has invalid sector offset: {}",
                loc.sector_offset
            )));
        }

        let stream_len = self.stream_len;
        let sector_end = (loc.sector_offset as u64)
            .checked_add(loc.sector_count as u64)
            .ok_or_else(|| {
                SaveError::InvalidRegionHeader("Sector offset calculation overflow".into())
            })?
            .checked_mul(SECTOR_SIZE as u64)
            .ok_or_else(|| {
                SaveError::InvalidRegionHeader("Sector byte offset calculation overflow".into())
            })?;

        if sector_end > stream_len {
            return Err(SaveError::InvalidRegionHeader(format!(
                "Chunk ({chunk_x}, {chunk_z}) sector allocation extends past EOF ({sector_end} > {stream_len})"
            )));
        }

        // Seek to chunk sector offset
        self.reader.seek(SeekFrom::Start(loc.file_offset()))?;

        // 4 bytes: length of chunk payload (big endian)
        let mut len_buf = [0u8; 4];
        self.reader.read_exact(&mut len_buf).map_err(|e| {
            SaveError::InvalidChunkData(format!(
                "Failed to read chunk length for ({chunk_x}, {chunk_z}): {e}"
            ))
        })?;
        let chunk_len = u32::from_be_bytes(len_buf);

        if chunk_len == 0 {
            return Ok(None);
        }

        let allocated_bytes = (loc.sector_count as u64) * (SECTOR_SIZE as u64);
        let max_payload_len = allocated_bytes.saturating_sub(4);
        if (chunk_len as u64) > max_payload_len {
            return Err(SaveError::InvalidChunkData(format!(
                "Chunk length {chunk_len} exceeds allocated sector capacity ({max_payload_len} bytes in {} sectors)",
                loc.sector_count
            )));
        }

        let chunk_payload_end = loc
            .file_offset()
            .checked_add(4)
            .and_then(|v| v.checked_add(chunk_len as u64))
            .ok_or_else(|| {
                SaveError::InvalidChunkData("Chunk payload offset calculation overflow".into())
            })?;
        if chunk_payload_end > stream_len {
            return Err(SaveError::InvalidChunkData(format!(
                "Chunk payload extends past stream length ({chunk_payload_end} > {stream_len})"
            )));
        }

        // 1 byte: compression type (high bit 0x80 indicates external `.mcc` chunk stream)
        let mut comp_type = [0u8; 1];
        self.reader.read_exact(&mut comp_type)?;
        let comp = comp_type[0];

        if (comp & EXTERNAL_STREAM_FLAG) != 0 {
            let inner_comp = comp & !EXTERNAL_STREAM_FLAG;
            return self
                .read_external_chunk_raw(chunk_x, chunk_z, inner_comp)
                .map(Some);
        }

        let compressed_size = (chunk_len - 1) as usize;
        let mut compressed_data = vec![0u8; compressed_size];
        self.reader.read_exact(&mut compressed_data)?;

        Ok(Some(RawCompressedChunk {
            comp_type: comp,
            data: compressed_data,
        }))
    }

    /// Decompresses a previously read [`RawCompressedChunk`] (thread-safe, no file I/O).
    pub(crate) fn decompress_raw(raw: &RawCompressedChunk) -> Result<Vec<u8>, SaveError> {
        Self::decompress_payload(raw.comp_type, &raw.data)
    }

    /// Reads and decompresses chunk payload bytes for world chunk `(chunk_x, chunk_z)`.
    ///
    /// Returns `Ok(None)` if the chunk is not generated or empty.
    pub(crate) fn read_chunk_decompressed(
        &mut self,
        chunk_x: i32,
        chunk_z: i32,
    ) -> Result<Option<Vec<u8>>, SaveError> {
        let Some(raw) = self.read_chunk_raw(chunk_x, chunk_z)? else {
            return Ok(None);
        };
        Self::decompress_raw(&raw).map(Some)
    }

    fn read_external_chunk_raw(
        &self,
        chunk_x: i32,
        chunk_z: i32,
        inner_comp: u8,
    ) -> Result<RawCompressedChunk, SaveError> {
        let read_cap = if inner_comp == 3 {
            MAX_DECOMPRESSED_CHUNK_SIZE as u64
        } else {
            (MAX_DECOMPRESSED_CHUNK_SIZE as u64) + 1024 * 1024
        };

        match &self.external {
            ExternalChunkSource::Dir(dir) => {
                let ext_path = dir.join(format!("c.{chunk_x}.{chunk_z}.mcc"));
                if !ext_path.is_file() {
                    return Err(SaveError::InvalidChunkData(format!(
                        "External chunk file missing: {}",
                        ext_path.display()
                    )));
                }
                let file = File::open(&ext_path)?;
                let mut raw = Vec::new();
                file.take(read_cap + 1).read_to_end(&mut raw)?;
                if (raw.len() as u64) > read_cap {
                    return Err(SaveError::InvalidChunkData(format!(
                        "External chunk {} exceeds {} byte size limit",
                        ext_path.display(),
                        read_cap
                    )));
                }
                Ok(RawCompressedChunk {
                    comp_type: inner_comp,
                    data: raw,
                })
            }
            ExternalChunkSource::Memory(chunks) => {
                let raw = chunks.get(&(chunk_x, chunk_z)).ok_or_else(|| {
                    SaveError::InvalidChunkData(format!(
                        "External chunk c.{chunk_x}.{chunk_z}.mcc missing from memory input"
                    ))
                })?;
                if (raw.len() as u64) > read_cap {
                    return Err(SaveError::InvalidChunkData(format!(
                        "External chunk c.{chunk_x}.{chunk_z}.mcc exceeds {read_cap} byte size limit"
                    )));
                }
                Ok(RawCompressedChunk {
                    comp_type: inner_comp,
                    data: raw.clone(),
                })
            }
        }
    }

    fn decompress_payload(comp_type: u8, data: &[u8]) -> Result<Vec<u8>, SaveError> {
        match comp_type {
            1 => Self::decompress_limited(GzDecoder::new(data), "GZip"),
            2 => Self::decompress_limited(ZlibDecoder::new(data), "Zlib"),
            3 => {
                if data.len() > MAX_DECOMPRESSED_CHUNK_SIZE {
                    return Err(SaveError::InvalidChunkData(format!(
                        "Uncompressed chunk size {} exceeds 64 MiB limit",
                        data.len()
                    )));
                }
                Ok(data.to_vec())
            }
            4 => super::lz4::decompress_lz4_block_stream(data, MAX_DECOMPRESSED_CHUNK_SIZE),
            other => Err(SaveError::UnsupportedCompression(other)),
        }
    }

    fn decompress_limited<RD: Read>(mut reader: RD, codec: &str) -> Result<Vec<u8>, SaveError> {
        let mut decompressed = Vec::new();
        let mut take = (&mut reader).take((MAX_DECOMPRESSED_CHUNK_SIZE as u64) + 1);
        take.read_to_end(&mut decompressed).map_err(|e| {
            SaveError::DecompressionFailed(format!("{codec} decompression error: {e}"))
        })?;
        if decompressed.len() > MAX_DECOMPRESSED_CHUNK_SIZE {
            return Err(SaveError::DecompressionFailed(format!(
                "{codec} decompressed chunk exceeded 64 MiB limit (got {} bytes)",
                decompressed.len()
            )));
        }
        Ok(decompressed)
    }
}

#[cfg(test)]
#[path = "region_tests.rs"]
mod tests;
