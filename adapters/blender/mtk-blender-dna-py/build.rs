use std::env;
use std::fs;
use std::path::PathBuf;

fn read_pyproject_version(manifest_dir: &str) -> Option<String> {
    let path = PathBuf::from(manifest_dir).join("pyproject.toml");
    let content = fs::read_to_string(path).ok()?;
    let mut in_project = false;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') {
            in_project = line == "[project]";
            continue;
        }
        if !in_project || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let val = val.trim();
                if let Some(stripped) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    return Some(stripped.to_string());
                }
                if let Some(stripped) = val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
                    return Some(stripped.to_string());
                }
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=pyproject.toml");
    println!("cargo:rerun-if-env-changed=MTK_PACKAGE_VERSION");

    let version = env::var("MTK_PACKAGE_VERSION")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            let manifest_dir = env::var("CARGO_MANIFEST_DIR").ok()?;
            read_pyproject_version(&manifest_dir)
        })
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());

    println!("cargo:rustc-env=MTK_PACKAGE_VERSION={version}");
}
