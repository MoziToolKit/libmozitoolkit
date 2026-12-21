mod alpha;
mod buffer;
mod loader;
mod padding;
mod palette;

pub use alpha::{batch_analyze_transparent_faces_f32, sample_alpha_f32, SampleMode};
pub use buffer::RgbaBuffer;
pub(crate) use buffer::{average_rgba_rect_rgb_hex, classify_rgba_rect_alpha_mode};
pub use loader::DecodedSprite;
pub(crate) use padding::apply_edge_clamping_padding;
