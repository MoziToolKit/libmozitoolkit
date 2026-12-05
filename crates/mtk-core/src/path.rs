use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
fn strip_windows_verbatim_prefix_str(raw: &str) -> Option<String> {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        if !rest.is_empty() {
            return Some(format!(r"\\{}", rest));
        }
        return None;
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        // Match standard drive-letter paths like `C:` or `C:\...`, leaving Volume GUID
        // or device namespace paths (`\\?\Volume{...}\...`) untouched.
        if bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return Some(rest.to_string());
        }
    }
    None
}

/// Canonicalizes `path` while stripping redundant Windows `\\?\` verbatim prefixes.
///
/// Matches Python `pathlib.Path.resolve()` and host file-picker semantics on Windows
/// (`C:\...` and `\\server\share\...` instead of `\\?\C:\...`). Falls back to
/// `path.to_path_buf()` when `canonicalize()` fails (for example on non-existent paths).
pub fn canonicalize_host_path(path: &Path) -> PathBuf {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    if let Some(raw) = canonical.to_str() {
        if let Some(stripped) = strip_windows_verbatim_prefix_str(raw) {
            return PathBuf::from(stripped);
        }
    }
    canonical
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_windows_verbatim_prefix_str() {
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\C:\Users\runner\Temp\mc").as_deref(),
            Some(r"C:\Users\runner\Temp\mc")
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\D:").as_deref(),
            Some(r"D:")
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\UNC\server\share\packs").as_deref(),
            Some(r"\\server\share\packs")
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\Volume{1234-5678}\mc"),
            None
        );
        assert_eq!(strip_windows_verbatim_prefix_str(r"/tmp/mc"), None);
    }

    #[test]
    fn test_canonicalize_host_path_removes_verbatim_prefix_and_missing_fallback() {
        let missing = Path::new("/nonexistent_mtk_test_dir_12345");
        assert_eq!(canonicalize_host_path(missing), missing.to_path_buf());

        let cwd = std::env::current_dir().expect("cwd");
        let resolved = canonicalize_host_path(&cwd);
        assert!(resolved.exists());
        assert!(!resolved.to_string_lossy().starts_with(r"\\?\"));
    }
}
