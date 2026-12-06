# `mtk-ctm`

Connected Textures Mod (CTM) rule parsers (OptiFine `.properties`, Continuity, Chisel `.png.mcmeta`, and Fusion), resource-stack rule discovery, sprite expansion, and spatial [`CtmSolver`](src/lib.rs) for MoziToolKit.

## 主要导出

- **规则与模型**: `CtmRule`, `CtmMethod`, `ConnectLogic`, `CtmConnectPredicate`, `BlockMatch`, `CtmOrientationMode`, `CtmOverlayLayer`, `CtmSymmetry`, `CtmResolvedFace`, `CtmTileRef`, `extract_block_name`, `extract_state_axis`
- **空间求解器**: `CtmSolver`, `NeighborSolidLookup`, `NeighborTileLookup`
- **资源栈发现与精灵扩展**:
  - `load_ctm_rules(stack: &ResourcePackStack) -> Result<Vec<CtmRule>, ResourceError>`
  - `build_ctm_solver(stack: &ResourcePackStack) -> Result<CtmSolver, ResourceError>`
  - `collect_sprites_including_ctm(stack: &ResourcePackStack, definition: &AtlasDefinition, ctm_rules: &[CtmRule]) -> Result<Vec<DiscoveredSprite>, ResourceError>`
