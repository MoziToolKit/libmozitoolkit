use std::collections::HashMap;

/// Parses Java `.properties` text with `#`/`!`/`//` comments, trailing `\` line continuations,
/// and `=` or `:` key-value separators.
pub(super) fn read_properties_map(content: &str) -> HashMap<String, String> {
    let mut props = HashMap::new();
    let mut logical_line = String::new();
    let mut continuing = false;

    let mut flush = |line: &str| {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('!')
            || trimmed.starts_with("//")
        {
            return;
        }
        let sep_idx = trimmed.find(['=', ':']);
        if let Some(idx) = sep_idx {
            let k = trimmed[..idx].trim().to_ascii_lowercase();
            let v = trimmed[idx + 1..].trim().to_string();
            if !k.is_empty() {
                props.insert(k, v);
            }
        }
    };

    for raw in content.lines() {
        let line = if continuing {
            raw.trim_start()
        } else {
            let t = raw.trim_start();
            if t.is_empty() || t.starts_with('#') || t.starts_with('!') || t.starts_with("//") {
                continue;
            }
            t
        };

        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        let trailing_backslashes = trimmed_end
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count();
        if trailing_backslashes % 2 == 1 {
            logical_line.push_str(&trimmed_end[..trimmed_end.len() - 1]);
            continuing = true;
        } else {
            logical_line.push_str(trimmed_end);
            flush(&logical_line);
            logical_line.clear();
            continuing = false;
        }
    }
    if !logical_line.is_empty() {
        flush(&logical_line);
    }

    props
}
