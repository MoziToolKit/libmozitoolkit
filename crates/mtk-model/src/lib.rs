// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

#![forbid(unsafe_code)]

mod baker;
mod block_entity;
mod builtin;
mod error;
mod export;
mod item;
mod parser;
mod static_entity;

// Top-level re-exports
pub use baker::{
    is_block_emissive, is_known_non_cube, is_opaque_block, BakedElement, BakedFace, BakedModel,
    BakedModelDatabase, BakedVariantGroup, ModelBakeFailure, ModelBaker,
};
pub use block_entity::{
    banner, skull, BannerPatternLayer, BlockEntityData, PlayerProfileData, SkullKind,
    TransformedBlockLayer, SUPPORTED_BLOCK_ENTITY_IDS,
};
pub use builtin::BuiltinModelRegistry;
pub use error::ModelError;
pub use export::mesh_to_obj_string;
pub use item::{
    bake_item_from_png_bytes, bake_item_generated_model, ItemMeshOptions, ItemModelSelector,
};
pub use parser::{
    normalize_canonical_blockstate, BakedObjFace, BlockModelJson, BlockState, BlockStateDefinition,
    BlockStateResolver, GuiLight, ItemDisplayContext, ItemTransforms, ModelOverride,
    ModelTransform, ObjAssetStore, ParsedMtlLibrary, ParsedObjModel, ResolvedBlockModel,
    RotationJson, RotationValue, TextureValue, VariantModel,
};
pub use static_entity::{
    CustomModelData, FramedItemData, OrderedF32, StaticEntityData, StaticEntityKind,
    SUPPORTED_STATIC_ENTITY_IDS,
};
