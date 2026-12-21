use serde::{Deserialize, Serialize};

/// Detailed animation frame configuration from `.png.mcmeta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AnimationFrame {
    Index(u32),
    Detailed {
        index: u32,
        /// Per-frame duration. Parsed for format compatibility; the atlas bake plays every frame
        /// for `frametime` ticks, so the host never sees a per-frame duration.
        #[serde(default = "default_frametime")]
        time: u32,
    },
}

impl AnimationFrame {
    pub fn index(&self) -> u32 {
        match self {
            AnimationFrame::Index(idx) => *idx,
            AnimationFrame::Detailed { index, .. } => *index,
        }
    }
}

fn default_frametime() -> u32 {
    1
}

/// The `"animation"` block inside a `.png.mcmeta` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationMetadata {
    /// Ticks per frame if not explicitly specified by frame entry. Default is 1.
    #[serde(default = "default_frametime")]
    pub frametime: u32,

    /// Whether to linearly interpolate between frames. Default is false.
    #[serde(default)]
    pub interpolate: bool,

    /// Optional explicit frame width override.
    #[serde(default)]
    pub width: Option<u32>,

    /// Optional explicit frame height override.
    #[serde(default)]
    pub height: Option<u32>,

    /// Sequence of frames. If None, frames are played sequentially from 0 to N-1.
    #[serde(default)]
    pub frames: Option<Vec<AnimationFrame>>,
}

impl AnimationMetadata {
    /// Parses a `.png.mcmeta` JSON string and returns its `"animation"` section, if present.
    pub fn parse_mcmeta_json(json_str: &str) -> Option<Self> {
        TextureMetadata::parse_json(json_str).ok()?.animation
    }

    /// Computes single-frame dimensions `(frame_width, frame_height)` matching vanilla
    /// `AnimationMetadataSection.calculateFrameSize`.
    pub fn calculate_frame_size(&self, img_w: u32, img_h: u32) -> (u32, u32) {
        match (self.width, self.height) {
            (Some(w), Some(h)) => (w.max(1), h.max(1)),
            (Some(w), None) => (w.max(1), img_h.max(1)),
            (None, Some(h)) => (img_w.max(1), h.max(1)),
            (None, None) => {
                let min_dim = img_w.min(img_h).max(1);
                (min_dim, min_dim)
            }
        }
    }

    /// Returns the source frame index corresponding to playback frame 0 (matching atlas
    /// `frame_0_uv_bounds` after `frames` reordering and invalid-frame filtering).
    pub fn first_frame_index(&self, total_frames: u32) -> u32 {
        self.frames
            .as_ref()
            .and_then(|frames| {
                frames.iter().find_map(|frame| {
                    let valid_time = match frame {
                        AnimationFrame::Index(_) => true,
                        AnimationFrame::Detailed { time, .. } => *time > 0,
                    };
                    let idx = frame.index();
                    (valid_time && idx < total_frames).then_some(idx)
                })
            })
            .unwrap_or(0)
    }
}

impl Default for AnimationMetadata {
    fn default() -> Self {
        Self {
            frametime: 1,
            interpolate: false,
            width: None,
            height: None,
            frames: None,
        }
    }
}

/// Root container for `.png.mcmeta` texture metadata.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct TextureMetadata {
    #[serde(default)]
    pub(crate) animation: Option<AnimationMetadata>,
}

impl TextureMetadata {
    pub(crate) fn parse_json(json_str: &str) -> Result<Self, serde_json::Error> {
        let trimmed = json_str.strip_prefix('\u{FEFF}').unwrap_or(json_str);
        serde_json::from_str(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_texture_metadata_parse_animation() {
        let json_data = r#"{
            "animation": {
                "frametime": 2,
                "interpolate": true
            }
        }"#;
        let meta = TextureMetadata::parse_json(json_data).unwrap();
        assert!(meta.animation.is_some());
        let anim = meta.animation.unwrap();
        assert_eq!(anim.frametime, 2);
        assert!(anim.interpolate);
    }
}
