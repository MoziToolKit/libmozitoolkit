use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::types::{DiscoveredResourcePack, RESOURCE_PACK_DIR_NAMES};
use super::util::{is_disabled_ext, sorted_dir_entries};

fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        if plus_as_space && bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses `resourcePacks:[...]` from a Minecraft `options.txt` file.
pub(super) fn parse_options_resource_packs(options_path: &Path) -> Vec<String> {
    if !options_path.is_file() {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(options_path) else {
        return Vec::new();
    };
    let content = String::from_utf8_lossy(&bytes);

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("resourcePacks:") {
            let raw_val = rest.trim();
            if let Ok(serde_json::Value::Array(arr)) =
                serde_json::from_str::<serde_json::Value>(raw_val)
            {
                return arr
                    .into_iter()
                    .map(|v| match v {
                        serde_json::Value::String(s) => s,
                        other => other.to_string(),
                    })
                    .collect();
            }
            if raw_val.starts_with('[') && raw_val.ends_with(']') {
                let inner = raw_val[1..raw_val.len() - 1].trim();
                if inner.is_empty() {
                    return Vec::new();
                }
                let mut items = Vec::new();
                let mut cur = String::new();
                let mut in_quotes = false;
                for ch in inner.chars() {
                    match ch {
                        '"' => in_quotes = !in_quotes,
                        ',' if !in_quotes => {
                            let item = cur
                                .trim()
                                .trim_matches(|c| c == '"' || c == '\'')
                                .to_string();
                            if !item.is_empty() {
                                items.push(item);
                            }
                            cur.clear();
                        }
                        _ => cur.push(ch),
                    }
                }
                let item = cur
                    .trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .to_string();
                if !item.is_empty() {
                    items.push(item);
                }
                return items;
            }
        }
    }
    Vec::new()
}

fn collect_candidate_pack_dirs(game_dir: &Path, fallback_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    let mut all_roots: Vec<&Path> = Vec::new();
    if game_dir.is_dir() {
        all_roots.push(game_dir);
    }
    for r in fallback_roots {
        if r.is_dir() && !all_roots.contains(&r.as_path()) {
            all_roots.push(r.as_path());
        }
    }

    for root in all_roots {
        for dname in RESOURCE_PACK_DIR_NAMES {
            let p = root.join(dname);
            if p.is_dir() {
                let resolved = p.canonicalize().unwrap_or_else(|_| p.clone());
                if seen.insert(resolved) {
                    dirs.push(p);
                }
            }
        }
    }
    dirs
}

fn scan_single_pack_dir(resourcepacks_dir: &Path) -> Vec<(PathBuf, bool)> {
    let mut found = Vec::new();
    if !resourcepacks_dir.is_dir() {
        return found;
    }

    for entry in sorted_dir_entries(resourcepacks_dir) {
        let Some(name_os) = entry.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let lower_name = name.to_ascii_lowercase();
        let disabled = is_disabled_ext(&lower_name);

        if entry.is_file() {
            if lower_name.ends_with(".zip") {
                found.push((entry, !disabled));
            } else if disabled && (lower_name.contains(".zip") || lower_name.ends_with(".disabled"))
            {
                found.push((entry, false));
            }
        } else if entry.is_dir() {
            if entry.join("pack.mcmeta").is_file() || entry.join("assets").is_dir() {
                found.push((entry, !disabled));
            } else {
                let subdirs: Vec<PathBuf> = sorted_dir_entries(&entry)
                    .into_iter()
                    .filter(|s| {
                        s.is_dir()
                            && !s
                                .file_name()
                                .map(|n| n.to_string_lossy().starts_with('.'))
                                .unwrap_or(true)
                    })
                    .collect();
                if subdirs.len() == 1 {
                    let sub = &subdirs[0];
                    if sub.join("pack.mcmeta").is_file() || sub.join("assets").is_dir() {
                        found.push((sub.clone(), !disabled));
                    }
                }
            }
        }
    }
    found
}

pub(super) fn resolve_instance_resource_packs(
    game_dir: &Path,
    fallback_roots: &[PathBuf],
) -> Vec<DiscoveredResourcePack> {
    let pack_dirs = collect_candidate_pack_dirs(game_dir, fallback_roots);
    if pack_dirs.is_empty() {
        return Vec::new();
    }

    let mut discovered_raw: Vec<(PathBuf, bool)> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for p_dir in &pack_dirs {
        for (p_path, initial_enabled) in scan_single_pack_dir(p_dir) {
            let key = p_path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if seen_names.insert(key) {
                discovered_raw.push((p_path, initial_enabled));
            }
        }
    }
    if discovered_raw.is_empty() {
        return Vec::new();
    }

    let mut options_file: Option<PathBuf> = None;
    let mut all_roots: Vec<&Path> = vec![game_dir];
    for r in fallback_roots {
        all_roots.push(r.as_path());
    }
    for cand in all_roots {
        if cand.is_dir() {
            let opt = cand.join("options.txt");
            if opt.is_file() {
                options_file = Some(opt);
                break;
            }
        }
    }

    let options_packs = options_file
        .as_deref()
        .map(parse_options_resource_packs)
        .unwrap_or_default();

    if !options_packs.is_empty() {
        let mut enabled_matches: Vec<(usize, DiscoveredResourcePack)> = Vec::new();
        let mut unmatched: Vec<DiscoveredResourcePack> = Vec::new();

        for (p_path, _) in discovered_raw {
            let name = p_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem = p_path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let lower_name = name.to_ascii_lowercase();
            let clean_name = if lower_name.ends_with(".disabled") {
                &name[..name.len() - 9]
            } else {
                &name[..]
            };
            let clean_lower = clean_name.to_ascii_lowercase();
            let stem_lower = stem.to_ascii_lowercase();

            let mut opt_idx: Option<usize> = None;
            if !lower_name.ends_with(".disabled") {
                for (idx, opt_entry) in options_packs.iter().enumerate() {
                    let clean_opt = opt_entry.strip_prefix("file/").unwrap_or(opt_entry);
                    let c1 = clean_opt.to_ascii_lowercase();
                    let c2 = percent_decode(clean_opt, true).to_ascii_lowercase();
                    let c3 = percent_decode(clean_opt, false).to_ascii_lowercase();
                    if clean_lower == c1
                        || clean_lower == c2
                        || clean_lower == c3
                        || stem_lower == c1
                        || stem_lower == c2
                        || stem_lower == c3
                    {
                        opt_idx = Some(idx);
                        break;
                    }
                }
            }

            if let Some(idx) = opt_idx {
                enabled_matches.push((
                    idx,
                    DiscoveredResourcePack {
                        path: p_path,
                        name,
                        enabled: true,
                        priority: idx as i32,
                    },
                ));
            } else {
                unmatched.push(DiscoveredResourcePack {
                    path: p_path,
                    name,
                    enabled: false,
                    priority: 9999,
                });
            }
        }

        enabled_matches.sort_by_key(|a| std::cmp::Reverse(a.0));
        unmatched.sort_by_key(|p| p.name.to_ascii_lowercase());
        let mut out: Vec<DiscoveredResourcePack> =
            enabled_matches.into_iter().map(|(_, p)| p).collect();
        out.extend(unmatched);
        return out;
    }

    let mut enabled_packs = Vec::new();
    let mut disabled_packs = Vec::new();
    for (idx, (p_path, is_en)) in discovered_raw.into_iter().enumerate() {
        let name = p_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_en {
            enabled_packs.push(DiscoveredResourcePack {
                path: p_path,
                name,
                enabled: true,
                priority: idx as i32,
            });
        } else {
            disabled_packs.push(DiscoveredResourcePack {
                path: p_path,
                name,
                enabled: false,
                priority: 9999,
            });
        }
    }
    enabled_packs.sort_by_key(|p| p.name.to_ascii_lowercase());
    disabled_packs.sort_by_key(|p| p.name.to_ascii_lowercase());
    enabled_packs.extend(disabled_packs);
    enabled_packs
}
