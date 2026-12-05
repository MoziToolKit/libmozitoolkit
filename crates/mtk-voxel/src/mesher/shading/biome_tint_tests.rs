use super::*;

#[test]
fn test_top_corner_samples_the_highest_quart_layer() {
    use crate::biome::SmoothedBiomeColumn;

    // 3D biome mode: 64 quart layers, each expanded to a 16x16 column grid.
    let mut cols = vec![SmoothedBiomeColumn::default(); 1024];
    for (index, col) in cols.iter_mut().enumerate() {
        let layer = index >> 8;
        col.grass_color = if layer == 3 {
            [0.0, 1.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        col.has_custom_grass = false;
    }

    // Top face of the topmost block: ly = 15, corner offsets reach cy = 16.
    let offsets = [[0, 0, 0], [0, 1, 0], [1, 0, 0], [1, 1, 0]];
    let tint_data = [0.0, 0.0, 1.0, mtk_material::TINT_TYPE_GRASS as f32];
    let (_, corners) = sample_quad_corner_biome_tints(
        Some(&cols),
        0,
        15,
        0,
        &offsets,
        tint_data,
        [0.0, 0.0, 0.0, 1.0],
        None,
        true,
    );

    for (index, corner) in corners.iter().enumerate() {
        assert!(
            (corner[1] - 1.0).abs() < 1e-5 && corner[0].abs() < 1e-5,
            "corner {index} at ly=15 must sample quart layer 3 (green), got {corner:?}"
        );
    }
}

#[test]
fn test_sample_quad_corner_biome_tints_none_biome_data_does_not_panic() {
    let offsets = [[0, 0, 0]; 4];
    let default_color = [0.2, 0.8, 0.2, 1.0];

    // 1. None biome_data with positive tint weight, smooth_blend = false
    let tint_data = [0.0, 0.0, 1.0, 0.0];
    let (td, corners) = sample_quad_corner_biome_tints(
        None,
        0,
        0,
        0,
        &offsets,
        tint_data,
        default_color,
        None,
        false,
    );
    assert_eq!(td, tint_data);
    assert_eq!(corners, [default_color; 4]);

    // 2. None biome_data with positive tint weight, smooth_blend = true
    let (td2, corners2) = sample_quad_corner_biome_tints(
        None,
        0,
        0,
        0,
        &offsets,
        tint_data,
        default_color,
        None,
        true,
    );
    assert_eq!(td2, tint_data);
    assert_eq!(corners2, [default_color; 4]);

    // 3. Negative tint weight
    let tint_data_neg = [0.0, 0.0, 0.0, 0.0];
    let (td3, corners3) = sample_quad_corner_biome_tints(
        None,
        0,
        0,
        0,
        &offsets,
        tint_data_neg,
        default_color,
        None,
        true,
    );
    assert_eq!(td3, tint_data_neg);
    assert_eq!(corners3, [default_color; 4]);

    // 4. Hardcoded tint type
    let tint_data_hardcoded = [0.0, 0.0, 1.0, mtk_material::TINT_TYPE_HARDCODED as f32];
    let (td4, corners4) = sample_quad_corner_biome_tints(
        None,
        0,
        0,
        0,
        &offsets,
        tint_data_hardcoded,
        default_color,
        None,
        true,
    );
    assert_eq!(td4, tint_data_hardcoded);
    assert_eq!(corners4, [default_color; 4]);
}

/// `GrassColorModifier.DARK_FOREST` darkens the colormap sample; sampling alone is too bright.
fn dark_forest_packed(sample: [f32; 3]) -> [f32; 3] {
    let bytes = sample.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u32);
    let packed = 0xFF00_0000 | (bytes[0] << 16) | (bytes[1] << 8) | bytes[2];
    let packed = ((packed & 0x00FE_FEFE) + 0x0028_340A) >> 1;
    [
        ((packed >> 16) & 0xFF) as f32 / 255.0,
        ((packed >> 8) & 0xFF) as f32 / 255.0,
        (packed & 0xFF) as f32 / 255.0,
    ]
}

fn sampled_grass(
    colormaps: &mtk_material::VanillaColormaps,
    column: &SmoothedBiomeColumn,
) -> [f32; 3] {
    colormaps.sample_grass_srgb_uv(column.colormap_uv[0], column.colormap_uv[1])
}

/// The sRGB transfer function, spelled out so the expectation does not reuse the code under test.
fn to_linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn dark_forest_grass_is_darkened_after_sampling() {
    let colormaps = mtk_material::VanillaColormaps::load_embedded();
    let column = crate::biome::get_point_column_biome("minecraft:dark_forest", 0, 0);
    assert!(
        !column.has_custom_grass,
        "dark_forest has no explicit grass_color; it uses a modifier"
    );

    let (color, is_override) = sample_column_tint_color(
        &column,
        mtk_material::TINT_TYPE_GRASS,
        Some(&colormaps),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert!(
        is_override,
        "the host cannot apply the modifier, so the colour must be shipped as an override"
    );

    let expected_srgb = dark_forest_packed(sampled_grass(&colormaps, &column));
    let expected: Vec<f32> = expected_srgb
        .iter()
        .map(|channel| to_linear(*channel))
        .collect();
    for (channel, want) in color[..3].iter().zip(expected.iter()) {
        assert!(
            (channel - want).abs() < 1.0 / 255.0,
            "dark_forest grass {channel} should be the darkened sample {want}"
        );
    }
}

#[test]
fn swamp_grass_ignores_the_colormap_and_keeps_its_noise_colour() {
    let colormaps = mtk_material::VanillaColormaps::load_embedded();
    let column = crate::biome::get_point_column_biome("minecraft:swamp", 0, 0);
    let (color, _) = sample_column_tint_color(
        &column,
        mtk_material::TINT_TYPE_GRASS,
        Some(&colormaps),
        [1.0, 1.0, 1.0, 1.0],
    );
    assert_eq!(
        color, column.grass_color,
        "swamp grass must stay the position-dependent colour"
    );
}
