use crate::{DecodedSprite, RgbaBuffer};
use mtk_resource::AnimationFrame;
use std::collections::{HashMap, HashSet};

/// Compacts animated sprite strips to only unique referenced frames (matching `SpriteContents.uniqueFrames`),
/// ordered by first appearance in `.mcmeta` `frames` so Frame 0 in the strip is always the first played frame.
///
/// Repeated frames (e.g. ping-pong animations) are NOT duplicated into the atlas image strip;
/// instead `metadata.frames` preserves the remapped playback schedule when it differs from `0..N-1`.
fn compact_animation_unique_frames(sprites: Vec<DecodedSprite>) -> Vec<DecodedSprite> {
    sprites
        .into_iter()
        .map(|mut sprite| {
            let Some((unique_order, remapped_frames)) = compute_unique_frame_plan(&sprite) else {
                return sprite;
            };
            let frame_height = sprite.frame_height;
            let source_frames = sprite.frame_count;
            if frame_height == 0 {
                return sprite;
            }

            let is_identity = unique_order.len() == source_frames as usize
                && unique_order
                    .iter()
                    .enumerate()
                    .all(|(i, &index)| index == i as u32);
            if !is_identity {
                sprite.albedo = reorder_strip(&sprite.albedo, &unique_order, frame_height);
                for companion in [
                    &mut sprite.normal,
                    &mut sprite.specular,
                    &mut sprite.overlay,
                    &mut sprite.emissive,
                    &mut sprite.normal_gl,
                    &mut sprite.orm,
                    &mut sprite.aux,
                ] {
                    *companion = companion.as_ref().map(|buf| {
                        reorder_companion(buf, &unique_order, frame_height, source_frames)
                    });
                }
                sprite.frame_count = unique_order.len() as u32;
            }

            if let Some(metadata) = sprite.metadata.as_mut() {
                metadata.frames = remapped_frames;
            }
            sprite
        })
        .collect()
}

/// Computes `(unique_source_indices, remapped_schedule)` matching `SpriteContents.uniqueFrames`.
///
/// Returns `None` when the sprite has no `frames` override or no valid frame entries.
pub(crate) fn compute_unique_frame_plan_from_meta(
    metadata: Option<&mtk_resource::AnimationMetadata>,
    frame_count: u32,
) -> Option<(Vec<u32>, Option<Vec<AnimationFrame>>)> {
    let frames = metadata?.frames.as_ref()?;
    if frames.is_empty() || frame_count == 0 {
        return None;
    }

    let valid: Vec<AnimationFrame> = frames
        .iter()
        .filter(|frame| {
            let valid_idx = frame.index() < frame_count;
            let valid_time = match frame {
                AnimationFrame::Index(_) => true,
                AnimationFrame::Detailed { time, .. } => *time > 0,
            };
            valid_idx && valid_time
        })
        .cloned()
        .collect();

    if valid.is_empty() {
        return None;
    }

    let mut seen = HashSet::new();
    let mut unique_indices = Vec::new();
    let mut index_remap = HashMap::new();
    for frame in &valid {
        let orig = frame.index();
        if seen.insert(orig) {
            let new_idx = unique_indices.len() as u32;
            unique_indices.push(orig);
            index_remap.insert(orig, new_idx);
        }
    }

    let remapped: Vec<AnimationFrame> = valid
        .into_iter()
        .map(|frame| match frame {
            AnimationFrame::Index(idx) => AnimationFrame::Index(index_remap[&idx]),
            AnimationFrame::Detailed { index, time } => AnimationFrame::Detailed {
                index: index_remap[&index],
                time,
            },
        })
        .collect();

    let is_sequential = remapped.len() == unique_indices.len()
        && remapped
            .iter()
            .enumerate()
            .all(|(i, f)| matches!(f, AnimationFrame::Index(idx) if *idx == i as u32));

    let final_frames = if is_sequential { None } else { Some(remapped) };
    Some((unique_indices, final_frames))
}

fn compute_unique_frame_plan(
    sprite: &DecodedSprite,
) -> Option<(Vec<u32>, Option<Vec<AnimationFrame>>)> {
    compute_unique_frame_plan_from_meta(sprite.metadata.as_ref(), sprite.frame_count)
}

fn reorder_strip(source: &RgbaBuffer, order: &[u32], frame_height: u32) -> RgbaBuffer {
    let mut out = RgbaBuffer::new(source.width, frame_height * order.len() as u32);
    for (destination, &frame) in order.iter().enumerate() {
        out.blit(
            source,
            0,
            frame * frame_height,
            0,
            destination as u32 * frame_height,
            source.width,
            frame_height,
        );
    }
    out
}

/// Reorders a companion layer when it is a full strip; single-frame companions are tiled later.
fn reorder_companion(
    source: &RgbaBuffer,
    order: &[u32],
    frame_height: u32,
    source_frames: u32,
) -> RgbaBuffer {
    if source.height == source_frames * frame_height {
        reorder_strip(source, order, frame_height)
    } else {
        source.clone()
    }
}

fn crop_optional_frame0(
    layer: &Option<RgbaBuffer>,
    frame_width: u32,
    frame_height: u32,
) -> Option<RgbaBuffer> {
    layer.as_ref().map(|buf| {
        let h = buf.height.min(frame_height);
        buf.crop(0, 0, buf.width.min(frame_width), h)
    })
}

pub(super) fn separate_static_and_anim_sprites(
    sprites: Vec<DecodedSprite>,
) -> (Vec<DecodedSprite>, Vec<DecodedSprite>) {
    let sprites = compact_animation_unique_frames(sprites);
    let mut static_sprites = Vec::with_capacity(sprites.len());
    let mut anim_sprites = Vec::new();

    for sp in sprites {
        if sp.frame_count > 1 {
            let static_sp = DecodedSprite {
                sprite_id: sp.sprite_id.clone(),
                albedo: sp.albedo.crop(0, 0, sp.frame_width, sp.frame_height),
                normal: crop_optional_frame0(&sp.normal, sp.frame_width, sp.frame_height),
                specular: crop_optional_frame0(&sp.specular, sp.frame_width, sp.frame_height),
                overlay: crop_optional_frame0(&sp.overlay, sp.frame_width, sp.frame_height),
                emissive: crop_optional_frame0(&sp.emissive, sp.frame_width, sp.frame_height),
                normal_gl: crop_optional_frame0(&sp.normal_gl, sp.frame_width, sp.frame_height),
                orm: crop_optional_frame0(&sp.orm, sp.frame_width, sp.frame_height),
                aux: crop_optional_frame0(&sp.aux, sp.frame_width, sp.frame_height),
                frame_width: sp.frame_width,
                frame_height: sp.frame_height,
                frame_count: 1,
                metadata: None,
            };
            static_sprites.push(static_sp);
            anim_sprites.push(sp);
        } else {
            static_sprites.push(sp);
        }
    }

    (static_sprites, anim_sprites)
}
