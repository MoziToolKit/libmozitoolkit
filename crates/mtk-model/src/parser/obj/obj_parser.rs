use glam::{Vec2, Vec3};

use super::{ParsedObjModel, RawObjFace};

#[inline]
fn resolve_obj_index(raw: isize, len: usize) -> Option<usize> {
    if raw > 0 {
        let idx = (raw - 1) as usize;
        (idx < len).then_some(idx)
    } else if raw < 0 {
        let offset = raw.unsigned_abs();
        (offset <= len && offset > 0).then(|| len - offset)
    } else {
        None
    }
}

fn logical_obj_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut buf = String::new();
    for raw in text.lines() {
        let stripped = raw.trim_end_matches('\r');
        if let Some(prefix) = stripped.strip_suffix('\\') {
            buf.push_str(prefix);
            buf.push(' ');
        } else if buf.is_empty() {
            lines.push(stripped.to_string());
        } else {
            buf.push_str(stripped);
            lines.push(std::mem::take(&mut buf));
        }
    }
    if !buf.is_empty() {
        lines.push(buf);
    }
    lines
}

impl ParsedObjModel {
    /// Parses a Wavefront `.obj` text payload supporting `v`, `vt`, `vn`, `f`, `mtllib`, `usemtl`,
    /// `o`, `g`, negative relative indices, and `\` line continuations.
    pub fn parse_str(text: &str) -> Self {
        let mut verts: Vec<Vec3> = Vec::new();
        let mut uvs: Vec<Vec2> = Vec::new();
        let mut norms: Vec<Vec3> = Vec::new();
        let mut mtllibs: Vec<String> = Vec::new();
        let mut faces: Vec<RawObjFace> = Vec::new();

        let mut cur_obj: Option<String> = None;
        let mut cur_groups: Vec<String> = Vec::new();
        let mut cur_mtl: Option<String> = None;

        for line in logical_obj_lines(text) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let Some(cmd) = parts.next() else {
                continue;
            };
            match cmd {
                "v" => {
                    let (Some(x), Some(y), Some(z)) = (
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                    ) else {
                        continue;
                    };
                    verts.push(Vec3::new(x, y, z));
                }
                "vt" => {
                    let (Some(u), Some(v)) = (
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                    ) else {
                        continue;
                    };
                    uvs.push(Vec2::new(u, v));
                }
                "vn" => {
                    let (Some(nx), Some(ny), Some(nz)) = (
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                        parts
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|v| v.is_finite()),
                    ) else {
                        continue;
                    };
                    norms.push(Vec3::new(nx, ny, nz));
                }
                "mtllib" => {
                    let arg = trimmed["mtllib".len()..].trim();
                    if !arg.is_empty() {
                        mtllibs.push(arg.to_string());
                    }
                }
                "usemtl" => {
                    let arg = trimmed["usemtl".len()..].trim();
                    cur_mtl = (!arg.is_empty()).then(|| arg.to_string());
                }
                "o" => {
                    let arg = trimmed["o".len()..].trim();
                    cur_obj = (!arg.is_empty()).then(|| arg.to_string());
                }
                "g" => {
                    cur_groups = parts.map(str::to_string).collect();
                }
                "f" => {
                    let mut f_verts = Vec::new();
                    let mut f_uvs = Vec::new();
                    let mut f_norms = Vec::new();
                    let mut valid = true;

                    for tok in parts {
                        let mut segs = tok.split('/');
                        let Some(vi_raw) = segs.next().and_then(|s| s.parse::<isize>().ok()) else {
                            valid = false;
                            break;
                        };
                        let Some(vi) = resolve_obj_index(vi_raw, verts.len()) else {
                            valid = false;
                            break;
                        };

                        let uv = segs
                            .next()
                            .filter(|s| !s.is_empty())
                            .and_then(|s| s.parse::<isize>().ok())
                            .and_then(|idx| resolve_obj_index(idx, uvs.len()))
                            .map(|idx| uvs[idx])
                            .unwrap_or(Vec2::ZERO);

                        let normal = segs
                            .next()
                            .filter(|s| !s.is_empty())
                            .and_then(|s| s.parse::<isize>().ok())
                            .and_then(|idx| resolve_obj_index(idx, norms.len()))
                            .map(|idx| norms[idx]);

                        f_verts.push(verts[vi]);
                        f_uvs.push(uv);
                        f_norms.push(normal);
                    }

                    if valid && f_verts.len() >= 3 {
                        faces.push(RawObjFace {
                            object_name: cur_obj.clone(),
                            group_names: cur_groups.clone(),
                            material: cur_mtl.clone(),
                            vertices: f_verts,
                            uvs: f_uvs,
                            normals: f_norms,
                        });
                    }
                }
                _ => {}
            }
        }

        Self { mtllibs, faces }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_finite_coords_and_isize_min_without_panicking() {
        let obj = "\
v NaN 0 0
v inf 1 2
v -inf 1 2
v 0 0 0
v 1 0 0
v 0 1 0
vt NaN 0
vt 0.5 0.5
vn inf 0 0
vn 0 0 1
f -9223372036854775808/1/1 1 2
f 1/1/1 2/1/1 3/1/1
";
        let parsed = ParsedObjModel::parse_str(obj);
        assert_eq!(parsed.faces.len(), 1);
        for v in &parsed.faces[0].vertices {
            assert!(v.is_finite());
        }
        for uv in &parsed.faces[0].uvs {
            assert!(uv.is_finite());
        }
        for n in parsed.faces[0].normals.iter().flatten() {
            assert!(n.is_finite());
        }
    }
}
