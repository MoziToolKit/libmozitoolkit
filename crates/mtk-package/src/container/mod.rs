//! Low-level `MTKP` binary container codec (64-byte header, TOC, zstd/raw chunks, mmap reader, atomic writer).

mod codec;
mod header;
mod reader;
mod toc;
mod writer;

pub use header::{PackageHeader, PackageProfile, CURRENT_VERSION_MAJOR};
pub use reader::MtkPackageReader;
pub use writer::{ChunkWriteOptions, MtkPackageFileWriter, MtkPackageWriter};
