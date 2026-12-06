use mtk_core::Direction;
use serde::{Deserialize, Serialize};

/// Symmetry modes for `random` and `repeat` CTM (mirrors Continuity `Symmetry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CtmSymmetry {
    #[default]
    None,
    Opposite,
    All,
}

impl CtmSymmetry {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "opposite" => CtmSymmetry::Opposite,
            "all" => CtmSymmetry::All,
            _ => CtmSymmetry::None,
        }
    }

    /// Maps a face direction according to Continuity `Symmetry.apply(Direction)`.
    #[inline]
    pub fn apply(self, face: Direction) -> Direction {
        match self {
            CtmSymmetry::None => face,
            CtmSymmetry::Opposite => match face {
                Direction::East => Direction::West,
                Direction::Up => Direction::Down,
                Direction::South => Direction::North,
                other => other,
            },
            CtmSymmetry::All => Direction::Down,
        }
    }
}

/// Orientation mode controlling how face-local 2D directions are derived
/// (mirrors Continuity `OrientationMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CtmOrientationMode {
    None,
    StateAxis,
    #[default]
    Texture,
}

impl CtmOrientationMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "state_axis" => Some(Self::StateAxis),
            "texture" => Some(Self::Texture),
            _ => None,
        }
    }

    /// Resolves effective `(up, left)` tangents for a face given the quad's texture tangents and
    /// blockstate string (mirrors Continuity `OrientationMode.getOrientation` + `DirectionMaps`).
    pub fn resolve_tangents(
        self,
        face: Direction,
        state: &str,
        quad_tangents: (Direction, Direction),
    ) -> (Direction, Direction) {
        match self {
            Self::None => face.canonical_face_tangents(),
            Self::Texture => quad_tangents,
            Self::StateAxis => {
                let (up, left) = face.canonical_face_tangents();
                let rot = state_axis_orientation_index(face, state);
                rotate_tangents_cw(up, left, rot)
            }
        }
    }
}

/// Extracts `axis=x|y|z` from a serialized blockstate string (e.g. `minecraft:oak_log[axis=x]`).
#[inline]
pub fn extract_state_axis(state: &str) -> Option<char> {
    let start = state.find('[')?;
    let body = state[start + 1..]
        .strip_suffix(']')
        .unwrap_or(&state[start + 1..]);
    for part in body.split(',') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == "axis" {
                return v.trim().chars().next().map(|c| c.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Continuity `OrientationMode.AXIS_ORIENTATIONS` (indexed by `[axis][Direction.ordinal()]`):
/// Java Direction ordinal order is `[DOWN, UP, NORTH, SOUTH, WEST, EAST]`.
fn state_axis_orientation_index(face: Direction, state: &str) -> u8 {
    const AXIS_ORIENTATIONS: [[u8; 6]; 3] = [
        [3, 3, 1, 3, 0, 2], // X
        [0, 0, 0, 0, 0, 0], // Y
        [2, 0, 2, 0, 1, 3], // Z
    ];
    let axis_idx = match extract_state_axis(state) {
        Some('x') => 0,
        Some('y') => 1,
        Some('z') => 2,
        _ => return 0,
    };
    let face_ord = match face {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    };
    AXIS_ORIENTATIONS[axis_idx][face_ord]
}

/// Rotates `(up, left)` by `steps` quarter-turns matching Continuity `DirectionMaps`:
/// `map[0] = [l, d, r, u]`, `map[1] = [d, r, u, l]`, `map[2] = [r, u, l, d]`, `map[3] = [u, l, d, r]`.
#[inline]
fn rotate_tangents_cw(up: Direction, left: Direction, steps: u8) -> (Direction, Direction) {
    let down = up.opposite();
    let right = left.opposite();
    match steps & 3 {
        0 => (up, left),
        1 => (left, down),
        2 => (down, right),
        _ => (right, up),
    }
}

/// Continuity `BaseProcessingPredicate.java:48-55`: rotates `lightFace` for `axis=x|z` blocks
/// before checking `faces=`.
#[inline]
pub(super) fn rotate_face_for_axis(face: Direction, state: &str) -> Direction {
    match extract_state_axis(state) {
        Some('x') => match face {
            Direction::Up => Direction::East,
            Direction::East => Direction::Down,
            Direction::Down => Direction::West,
            Direction::West => Direction::Up,
            other => other,
        },
        Some('z') => match face {
            Direction::Up => Direction::South,
            Direction::South => Direction::Down,
            Direction::Down => Direction::North,
            Direction::North => Direction::Up,
            other => other,
        },
        _ => face,
    }
}
