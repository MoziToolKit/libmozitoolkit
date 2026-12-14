import * as THREE from 'three';

/**
 * Decodes a raw PNG chunk from `WasmScenePackage` / `WasmSaveWorld` via browser
 * `createImageBitmap` without pixel-copying inside WASM linear memory.
 */
export async function loadAtlasTexture(reader, chunkId, { srgb, isAnimated }) {
  if (!chunkId) return null;
  const pngBytes = reader.read_texture_png(chunkId);
  const blob = new Blob([pngBytes], { type: 'image/png' });
  const bitmap = await createImageBitmap(blob, {
    imageOrientation: 'flipY',
    colorSpaceConversion: 'none',
    premultiplyAlpha: 'none',
  });

  const tex = new THREE.Texture(bitmap);
  tex.flipY = false;
  tex.colorSpace = srgb ? THREE.SRGBColorSpace : THREE.NoColorSpace;
  tex.wrapS = THREE.ClampToEdgeWrapping;
  tex.wrapT = THREE.ClampToEdgeWrapping;
  tex.magFilter = THREE.NearestFilter;
  // Atlases are baked with mip_level = 0 (2px edge padding); generating full mip chains
  // bleeds neighboring sprites and fades cutout alpha on distant leaves/glass.
  tex.minFilter = THREE.NearestFilter;
  tex.generateMipmaps = false;
  tex.needsUpdate = true;
  return tex;
}

/**
 * Creates a Three.js PBR material implementing Blender `MtkPackedV1` +
 * `MC_Biome_Tint` + `MC_Animated_UV_Mapping` with explicit render-layer routing:
 * - `'opaque'`: solid depth-written front-face pass with zero alpha discard.
 * - `'cutout'`: binary alpha-tested pass (`alphaTest = cutoutAlphaTest`).
 * - `'translucent'`: exact front-to-back Depth Peeling OIT pass outputting premultiplied linear HDR.
 */
export function createMtkPbrMaterial({
  albedoTex,
  overlayTex,
  normalTex,
  ormTex,
  auxTex,
  renderLayer,
  hasAnimAttrs,
  materialConfig,
  animationUniforms,
  peelUniforms,
}) {
  const layer = renderLayer || 'opaque';
  const isCutout = layer === 'cutout';
  const isTranslucent = layer === 'translucent';

  const mat = new THREE.MeshStandardMaterial({
    map: albedoTex,
    normalMap: normalTex || null,
    roughness: ormTex ? 1.0 : materialConfig.defaultRoughness,
    metalness: ormTex ? 1.0 : 0.0,
    alphaTest: isCutout ? materialConfig.cutoutAlphaTest : 0.0,
    transparent: false,
    blending: isTranslucent ? THREE.NoBlending : THREE.NormalBlending,
    side: THREE.FrontSide,
    depthWrite: true,
    depthTest: true,
  });

  mat.userData.mtkTextures = [albedoTex, overlayTex, normalTex, ormTex, auxTex].filter(Boolean);
  mat.userData.renderLayer = layer;

  const timeUniform = { value: 0.0 };
  if (hasAnimAttrs && animationUniforms) {
    animationUniforms.push(timeUniform);
  }

  const atlasW = albedoTex?.image?.width ?? 512;
  const atlasH = albedoTex?.image?.height ?? 512;

  mat.customProgramCacheKey = () =>
    `mtk-pbr-${layer}-${hasAnimAttrs ? 'anim' : 'static'}`;

  mat.onBeforeCompile = (shader) => {
    shader.uniforms.uTime = timeUniform;
    shader.uniforms.uAtlasSize = { value: new THREE.Vector2(atlasW, atlasH) };
    shader.uniforms.uOverlayMap = { value: overlayTex };
    shader.uniforms.uOrmMap = { value: ormTex };
    shader.uniforms.uAuxMap = { value: auxTex };
    shader.uniforms.uHasOverlay = { value: overlayTex ? 1.0 : 0.0 };
    shader.uniforms.uHasOrm = { value: ormTex ? 1.0 : 0.0 };
    shader.uniforms.uHasAux = { value: auxTex ? 1.0 : 0.0 };
    shader.uniforms.uEmissionStrength = { value: materialConfig.emissionStrength };
    shader.uniforms.uTicksPerSecond = { value: materialConfig.ticksPerSecond };

    if (isTranslucent && peelUniforms) {
      shader.uniforms.uOpaqueDepth = peelUniforms.uOpaqueDepth;
      shader.uniforms.uPrevDepth = peelUniforms.uPrevDepth;
      shader.uniforms.uPeelPass = peelUniforms.uPeelPass;
      shader.uniforms.uTranslucentDiscard = { value: materialConfig.translucentAlphaDiscard };
    }

    const animAttrDecl = hasAnimAttrs
      ? `attribute vec3 mtkAnimTiming;
        attribute vec3 mtkAnimFrameSize;
        varying vec3 vAnimTiming;
        varying vec3 vAnimFrameSize;`
      : '';
    const animAttrAssign = hasAnimAttrs
      ? `vAnimTiming = mtkAnimTiming;
        vAnimFrameSize = mtkAnimFrameSize;`
      : '';
    const animFragHeader = hasAnimAttrs
      ? `varying vec3 vAnimTiming;
        varying vec3 vAnimFrameSize;`
      : '';
    const animFragBody = hasAnimAttrs
      ? `if (vAnimTiming.x <= 1.0) {
            currUv = baseUv;
            nextUv = baseUv;
            blendFac = 0.0;
            return;
          }
          float totalFrames = max(vAnimTiming.x, 1.0);
          float frametime = max(vAnimTiming.y, 1.0);
          float interp = vAnimTiming.z;
          float phase = (uTime * uTicksPerSecond) / frametime;
          float currFrame = mod(floor(phase), totalFrames);
          float nextFrame = mod(currFrame + 1.0, totalFrames);
          blendFac = fract(phase) * interp;
          float stepV = max(vAnimFrameSize.y, 1.0) / max(uAtlasSize.y, 1.0);
          currUv = vec2(baseUv.x, baseUv.y - currFrame * stepV);
          nextUv = vec2(baseUv.x, baseUv.y - nextFrame * stepV);`
      : `currUv = baseUv;
          nextUv = baseUv;
          blendFac = 0.0;`;

    const peelVertDecl = isTranslucent ? 'invariant gl_Position;' : '';
    const peelFragHeader = isTranslucent
      ? `uniform sampler2D uOpaqueDepth;
        uniform sampler2D uPrevDepth;
        uniform float uPeelPass;
        uniform float uTranslucentDiscard;`
      : '';
    const peelDepthTest = isTranslucent
      ? `ivec2 mtkPeelPx = ivec2(gl_FragCoord.xy);
        float mtkOpaqueZ = texelFetch(uOpaqueDepth, mtkPeelPx, 0).r;
        if (gl_FragCoord.z >= mtkOpaqueZ) discard;
        if (uPeelPass > 0.5) {
          float mtkPrevZ = texelFetch(uPrevDepth, mtkPeelPx, 0).r;
          if (gl_FragCoord.z <= mtkPrevZ) discard;
        }`
      : '';
    const peelAlphaDiscard = isTranslucent
      ? `if (diffuseColor.a < uTranslucentDiscard) discard;`
      : '';

    shader.vertexShader = shader.vertexShader
      .replace(
        '#include <common>',
        `#include <common>
        ${peelVertDecl}
        attribute vec4 mtkColor;
        attribute vec2 mtkTintWeights;
        attribute vec4 mtkUvTransform;
        varying vec4 vMtkColor;
        varying vec2 vTintWeights;
        varying vec2 vMtkUv;
        varying vec4 vMtkUvTransform;
        ${animAttrDecl}`,
      )
      .replace(
        '#include <begin_vertex>',
        `#include <begin_vertex>
        vMtkColor = mtkColor;
        vTintWeights = mtkTintWeights;
        vMtkUv = uv;
        vMtkUvTransform = mtkUvTransform;
        ${animAttrAssign}`,
      );

    shader.fragmentShader = shader.fragmentShader
      .replace(
        '#include <common>',
        `#include <common>
        uniform float uTime;
        uniform float uTicksPerSecond;
        uniform vec2 uAtlasSize;
        uniform sampler2D uOverlayMap;
        uniform sampler2D uOrmMap;
        uniform sampler2D uAuxMap;
        uniform float uHasOverlay;
        uniform float uHasOrm;
        uniform float uHasAux;
        uniform float uEmissionStrength;
        varying vec4 vMtkColor;
        varying vec2 vTintWeights;
        varying vec2 vMtkUv;
        varying vec4 vMtkUvTransform;
        ${animFragHeader}
        ${peelFragHeader}

        // Mirrors Blender MC_Atlas_UV_Bounds_Tiling: greedy-merged quads store local
        // tiled UVs [0..W, 0..H] in vMtkUv and sprite bounds [u_min, v_min, u_size, v_size]
        // in vMtkUvTransform; unmerged 1x1 / complex faces carry zero size and bypass.
        vec2 resolveMtkAtlasUv(in vec2 rawUv, in vec4 uvTransform) {
          float isTiled = step(1e-6, uvTransform.z) * step(1e-6, uvTransform.w);
          vec2 localUv = clamp(fract(rawUv), vec2(0.0001), vec2(0.9999));
          vec2 tiledUv = uvTransform.xy + localUv * uvTransform.zw;
          return mix(rawUv, tiledUv, isTiled);
        }

        void computeMtkAnimUvs(in vec2 baseUv, out vec2 currUv, out vec2 nextUv, out float blendFac) {
          ${animFragBody}
        }`,
      )
      .replace(
        '#include <clipping_planes_fragment>',
        `#include <clipping_planes_fragment>
        ${peelDepthTest}`,
      )
      .replace(
        '#include <map_fragment>',
        `vec2 mtkBaseUv = resolveMtkAtlasUv(vMtkUv, vMtkUvTransform);
        vec2 mtkCurrUv;
        vec2 mtkNextUv;
        float mtkAnimBlend;
        computeMtkAnimUvs(mtkBaseUv, mtkCurrUv, mtkNextUv, mtkAnimBlend);

        #ifdef USE_MAP
          vec4 baseSample = textureLod(map, mtkCurrUv, 0.0);
          if (mtkAnimBlend > 0.001) {
            vec4 nextSample = textureLod(map, mtkNextUv, 0.0);
            baseSample = mix(baseSample, nextSample, mtkAnimBlend);
          }
        #else
          vec4 baseSample = vec4(1.0);
        #endif

        vec4 overlaySample = vec4(0.0);
        if (uHasOverlay > 0.5) {
          overlaySample = textureLod(uOverlayMap, mtkCurrUv, 0.0);
          if (mtkAnimBlend > 0.001) {
            vec4 nextOv = textureLod(uOverlayMap, mtkNextUv, 0.0);
            overlaySample = mix(overlaySample, nextOv, mtkAnimBlend);
          }
        }

        // MC_Biome_Tint: apply tint independently to base & overlay, then composite
        vec3 baseTint = mix(vec3(1.0), vMtkColor.rgb, vTintWeights.x);
        vec3 overlayTint = mix(vec3(1.0), vMtkColor.rgb, vTintWeights.y);
        vec3 tintedBase = baseSample.rgb * baseTint;
        vec3 tintedOverlay = overlaySample.rgb * overlayTint;
        vec3 compositedAlbedo = mix(tintedBase, tintedOverlay, overlaySample.a);
        float compositedAlpha = overlaySample.a + baseSample.a * (1.0 - overlaySample.a);

        float texAo = 1.0;
        float ormRough = 1.0;
        float ormMetal = 0.0;
        float ormEmit = 0.0;
        if (uHasOrm > 0.5) {
          vec4 ormSample = textureLod(uOrmMap, mtkCurrUv, 0.0);
          if (mtkAnimBlend > 0.001) {
            vec4 nextOrm = textureLod(uOrmMap, mtkNextUv, 0.0);
            ormSample = mix(ormSample, nextOrm, mtkAnimBlend);
          }
          texAo = ormSample.r;
          ormRough = ormSample.g;
          ormMetal = ormSample.b;
          ormEmit = ormSample.a;
        }

        // MtkPackedV1: BaseColor = albedo * orm.R * vertex_ao; Emission uses clean tinted albedo
        diffuseColor.rgb *= compositedAlbedo * texAo * vMtkColor.a;
        diffuseColor.a *= compositedAlpha;
        ${peelAlphaDiscard}`,
      )
      .replace(
        '#include <roughnessmap_fragment>',
        `float roughnessFactor = roughness * ormRough;`,
      )
      .replace(
        '#include <metalnessmap_fragment>',
        `float metalnessFactor = metalness * ormMetal;`,
      )
      .replace(
        '#include <normal_fragment_maps>',
        `#ifdef USE_NORMALMAP_OBJECTSPACE
          normal = textureLod(normalMap, mtkCurrUv, 0.0).xyz * 2.0 - 1.0;
          if (mtkAnimBlend > 0.001) {
            vec3 nextNormal = textureLod(normalMap, mtkNextUv, 0.0).xyz * 2.0 - 1.0;
            normal = normalize(mix(normal, nextNormal, mtkAnimBlend));
          }
          #ifdef FLIP_SIDED
            normal = - normal;
          #endif
          #ifdef DOUBLE_SIDED
            normal = normal * faceDirection;
          #endif
          normal = normalize(normalMatrix * normal);
        #elif defined(USE_NORMALMAP_TANGENTSPACE)
          vec3 mapN = textureLod(normalMap, mtkCurrUv, 0.0).xyz * 2.0 - 1.0;
          if (mtkAnimBlend > 0.001) {
            vec3 nextMapN = textureLod(normalMap, mtkNextUv, 0.0).xyz * 2.0 - 1.0;
            mapN = normalize(mix(mapN, nextMapN, mtkAnimBlend));
          }
          mapN.xy *= normalScale;
          normal = normalize(tbn * mapN);
        #endif`,
      )
      .replace(
        '#include <emissivemap_fragment>',
        `totalEmissiveRadiance += compositedAlbedo * ormEmit * uEmissionStrength;`,
      );

    if (isTranslucent) {
      // Preserve true alpha through Three.js's `#include <opaque_fragment>` (which otherwise
      // forces `diffuseColor.a = 1.0` when `transparent: false`), then premultiply linear HDR
      // color after `#include <fog_fragment>` for exact Front-to-Back UNDER accumulation.
      shader.fragmentShader = shader.fragmentShader
        .replace(
          '#include <opaque_fragment>',
          `gl_FragColor = vec4( outgoingLight, diffuseColor.a );`,
        )
        .replace(
          '#include <premultiplied_alpha_fragment>',
          `gl_FragColor.rgb *= gl_FragColor.a;`,
        );
    }
  };

  return mat;
}
