use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::super::header::{PackageHeader, PackageProfile};
use super::{ChunkWriteOptions, MtkPackageWriter};
use crate::error::{PackageError, PackageResult};

/// Atomic package writer targeting a filesystem path.
///
/// Writes into a hidden sibling temporary file, fsyncs it before publish, and
/// moves it into place on [`finish`](Self::finish):
/// - POSIX (Linux/macOS): an existing `path` can remain memory-mapped cleanly while
///   `rename` atomically swaps the directory entry.
/// - Windows: the destination is never truncated while a mapped view exists
///   (`ERROR_USER_MAPPED_FILE`); the replacement is fully written before the
///   old file is touched. Callers must still drop *their own* mapped views
///   before calling `finish`, because Windows cannot replace an open file.
///
/// A writer that is dropped without reaching `finish` removes its temporary
/// file, leaving any previous package untouched.
pub struct MtkPackageFileWriter {
    inner: Option<MtkPackageWriter<BufWriter<File>>>,
    sync_file: Option<File>,
    temp_path: PathBuf,
    final_path: PathBuf,
    committed: bool,
}

/// Process-unique suffix so concurrent writers never collide on temp names.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

impl MtkPackageFileWriter {
    /// Creates a writer that publishes to `path` when [`finish`](Self::finish) succeeds.
    pub fn create(
        path: impl AsRef<Path>,
        profile: PackageProfile,
        fingerprint: [u8; 16],
    ) -> PackageResult<Self> {
        let final_path = path.as_ref().to_path_buf();
        if let Some(parent) = final_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let temp_path = temporary_sibling(&final_path);
        // Only our own stale temp from a crashed run can collide (same pid+seq).
        let _ = fs::remove_file(&temp_path);

        let file = create_protected_temp_file(&temp_path)?;
        let sync_file = file.try_clone().ok();
        let buffered = BufWriter::with_capacity(256 * 1024, file);
        let inner = match MtkPackageWriter::new(buffered, profile, fingerprint) {
            Ok(writer) => writer,
            Err(err) => {
                drop(sync_file);
                let _ = fs::remove_file(&temp_path);
                return Err(err);
            }
        };

        Ok(Self {
            inner: Some(inner),
            sync_file,
            temp_path,
            final_path,
            committed: false,
        })
    }

    fn inner_mut(&mut self) -> PackageResult<&mut MtkPackageWriter<BufWriter<File>>> {
        self.inner.as_mut().ok_or(PackageError::WriterClosed)
    }

    /// Adds a chunk to the package. See [`MtkPackageWriter::add_chunk`].
    pub fn add_chunk(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        decompressed_data: &[u8],
        options: &ChunkWriteOptions,
    ) -> PackageResult<()> {
        self.inner_mut()?
            .add_chunk(chunk_type, identifier, decompressed_data, options)
    }

    /// Streams a chunk directly into the package. See [`MtkPackageWriter::write_chunk_with`].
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
        self.inner_mut()?
            .write_chunk_with(chunk_type, identifier, options, f)
    }

    /// Appends string data as a chunk. See [`MtkPackageWriter::add_str_chunk`].
    pub fn add_str_chunk(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        str_data: &str,
        options: &ChunkWriteOptions,
    ) -> PackageResult<()> {
        self.inner_mut()?
            .add_str_chunk(chunk_type, identifier, str_data, options)
    }

    /// Appends JSON-serializable data as a chunk. See [`MtkPackageWriter::add_json_chunk`].
    pub fn add_json_chunk<T: serde::Serialize>(
        &mut self,
        chunk_type: [u8; 4],
        identifier: impl Into<String>,
        value: &T,
        options: &ChunkWriteOptions,
    ) -> PackageResult<()> {
        self.inner_mut()?
            .add_json_chunk(chunk_type, identifier, value, options)
    }

    /// Finalizes the package, flushes it to disk and atomically publishes it.
    pub fn finish(mut self) -> PackageResult<PackageHeader> {
        let inner = self.inner.take().ok_or(PackageError::WriterClosed)?;
        let header = inner.finish()?;

        // Flush the OS write-back cache before the rename so a crash cannot
        // publish a file whose contents were never persisted.
        if let Some(sync_file) = self.sync_file.take() {
            sync_file.sync_all()?;
        }

        replace_file(&self.temp_path, &self.final_path)?;
        self.committed = true;
        Ok(header)
    }
}

impl Drop for MtkPackageFileWriter {
    fn drop(&mut self) {
        if !self.committed {
            // Release open OS handles before deleting the temp file (required on Windows).
            self.inner.take();
            self.sync_file.take();
            // Best effort: never leave a partially written package behind.
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

fn create_protected_temp_file(temp_path: &Path) -> std::io::Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1): allow read inspection if needed, but block external
        // processes (Explorer, scripts) from deleting or overwriting the temp file
        // while baking is in progress.
        const FILE_SHARE_READ: u32 = 1;
        opts.share_mode(FILE_SHARE_READ);
    }
    opts.open(temp_path)
}

fn temporary_sibling(final_path: &Path) -> PathBuf {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let file_name = final_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("package.mtkpkg");
    let temp_name = format!(".{}.{}.{}.tmp", file_name, std::process::id(), sequence);
    match final_path.parent() {
        Some(parent) => parent.join(temp_name),
        None => PathBuf::from(temp_name),
    }
}

pub(super) fn replace_file(temp_path: &Path, final_path: &Path) -> PackageResult<()> {
    // POSIX `rename` and Windows `MoveFileEx(MOVEFILE_REPLACE_EXISTING)` both
    // replace an existing destination atomically when no conflicting handle is
    // open. On Windows an open mapped view makes this fail; the caller is
    // responsible for releasing its own reader first.
    //
    // A short retry also covers transient Windows sharing violations from
    // antivirus/indexers that briefly open freshly written files.
    let mut last_error = None;
    for attempt in 0..3u64 {
        match fs::rename(temp_path, final_path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_error = Some(err);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(20 * (attempt + 1)));
                }
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| std::io::Error::other("rename failed without error"))
        .into())
}
