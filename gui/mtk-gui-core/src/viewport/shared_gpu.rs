//! Process-wide shared `wgpu` context and zero-copy CPU/GPU asset sharing hub.
//!
//! All windows hosted by one `mtk-gui` process share a single `wgpu::Instance`, `Adapter`,
//! `Device`, `Queue`, and weak-referenced CPU/GPU asset pools keyed by `(canonical_path, len, mtime_ns)`.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::UNIX_EPOCH;

use winit::window::Window;

use super::depth_pick::{create_depth_view, DepthPicker, DEPTH_FORMAT};
use super::{ViewportRectPx, WindowViewport};

/// Content-versioned cache key for on-disk asset bundles (e.g. `.mtkcache`).
///
/// Re-baking or replacing the file changes `len` and/or `mtime_ns`, invalidating stale
/// CPU and GPU cache entries automatically without hashing gigabytes of PNGs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssetFileKey {
    pub canonical_path: PathBuf,
    pub len: u64,
    pub mtime_ns: u128,
}

impl AssetFileKey {
    /// Builds a key from `path` using `fs::canonicalize` and `fs::metadata`.
    /// Returns `None` if the path does not exist or metadata cannot be read.
    pub fn from_path(path: &Path) -> Option<Self> {
        let canonical_path = fs::canonicalize(path).ok()?;
        let meta = fs::metadata(&canonical_path).ok()?;
        let len = meta.len();
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Some(Self {
            canonical_path,
            len,
            mtime_ns,
        })
    }
}

/// Immutable uploaded GPU texture entry owned by a [`SharedGpuAtlas`].
pub struct GpuTextureEntry {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// Process-shared immutable atlas texture table shared zero-copy across all windows.
pub struct SharedGpuAtlas {
    textures: HashMap<String, GpuTextureEntry>,
}

impl SharedGpuAtlas {
    pub fn empty() -> Arc<Self> {
        Arc::new(Self {
            textures: HashMap::new(),
        })
    }

    #[inline]
    pub fn get(&self, name: &str) -> Option<&GpuTextureEntry> {
        self.textures.get(name)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }
}

/// Process-wide weak-referenced CPU & GPU asset registry.
///
/// Entries stay alive only while at least one open window holds a strong `Arc`; as soon as
/// the last window referencing an asset bundle closes or swaps away, RAM and VRAM are reclaimed.
#[derive(Default)]
pub struct SharedAssetHub {
    cpu_cache: Mutex<HashMap<(TypeId, AssetFileKey), Weak<dyn Any + Send + Sync>>>,
    gpu_atlas_cache: Mutex<HashMap<AssetFileKey, Weak<SharedGpuAtlas>>>,
}

impl SharedAssetHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Looks up a live shared CPU asset entry by type and file key.
    pub fn get_cpu<T: Any + Send + Sync + 'static>(&self, key: &AssetFileKey) -> Option<Arc<T>> {
        let map_key = (TypeId::of::<T>(), key.clone());
        let mut guard = self.cpu_cache.lock().ok()?;
        let hit = guard.get(&map_key).and_then(|weak| weak.upgrade());
        match hit {
            Some(arc) => arc.downcast::<T>().ok(),
            None => {
                guard.remove(&map_key);
                None
            }
        }
    }

    /// Inserts a weak reference to `val` and opportunistically prunes expired entries.
    pub fn insert_cpu<T: Any + Send + Sync + 'static>(&self, key: AssetFileKey, val: &Arc<T>) {
        let Ok(mut guard) = self.cpu_cache.lock() else {
            return;
        };
        guard.retain(|_, w| w.strong_count() > 0);
        let erased: Weak<T> = Arc::downgrade(val);
        guard.insert(
            (TypeId::of::<T>(), key),
            erased as Weak<dyn Any + Send + Sync>,
        );
    }

    /// Returns a cached CPU asset or invokes `load` outside the cache lock on miss.
    pub fn get_or_load_cpu<T: Any + Send + Sync + 'static>(
        &self,
        key: Option<&AssetFileKey>,
        load: impl FnOnce() -> T,
    ) -> Arc<T> {
        if let Some(k) = key {
            if let Some(existing) = self.get_cpu::<T>(k) {
                return existing;
            }
        }
        let built = Arc::new(load());
        if let Some(k) = key {
            self.insert_cpu(k.clone(), &built);
        }
        built
    }

    /// Looks up a live shared GPU atlas bundle by file key.
    pub fn get_gpu_atlas(&self, key: &AssetFileKey) -> Option<Arc<SharedGpuAtlas>> {
        let mut guard = self.gpu_atlas_cache.lock().ok()?;
        let hit = guard.get(key).and_then(|w| w.upgrade());
        if hit.is_none() {
            guard.remove(key);
        }
        hit
    }

    /// Inserts a weak reference to `atlas` and opportunistically prunes expired entries.
    pub fn insert_gpu_atlas(&self, key: AssetFileKey, atlas: &Arc<SharedGpuAtlas>) {
        let Ok(mut guard) = self.gpu_atlas_cache.lock() else {
            return;
        };
        guard.retain(|_, w| w.strong_count() > 0);
        guard.insert(key, Arc::downgrade(atlas));
    }
}

/// Process-wide shared `wgpu` device, queue, and adapter used across all open windows.
pub struct SharedGpuContext {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_format: wgpu::TextureFormat,
    asset_hub: Arc<SharedAssetHub>,
}

impl SharedGpuContext {
    /// Creates the shared GPU device from the first window and returns its paired [`WindowViewport`].
    pub fn new_for_window(
        window: Arc<Window>,
        device_label: &str,
        asset_hub: Arc<SharedAssetHub>,
    ) -> Result<(Arc<Self>, WindowViewport), String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance
            .create_surface(window)
            .map_err(|e| format!("Failed creating wgpu surface: {e}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("No compatible GPU adapter found: {e}"))?;

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some(device_label),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .map_err(|e| format!("Failed creating wgpu device: {e}"))?;

        // Prevent uncaptured GPU validation errors from panicking/aborting sibling windows.
        device.on_uncaptured_error(Arc::new(|err| {
            eprintln!("[mtk-gui] wgpu uncaptured error: {err}");
        }));

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let alpha_mode = caps.alpha_modes[0];

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let gpu = Arc::new(Self {
            instance,
            adapter,
            device,
            queue,
            surface_format,
            asset_hub,
        });
        let viewport = build_window_viewport(Arc::clone(&gpu), surface, config);
        Ok((gpu, viewport))
    }

    /// Creates a new per-window swapchain, depth buffer, depth picker, and `egui-wgpu` renderer
    /// sharing this process's `Device` and `Queue`.
    pub fn create_window_viewport(
        self: &Arc<Self>,
        window: Arc<Window>,
    ) -> Result<WindowViewport, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let surface = self
            .instance
            .create_surface(window)
            .map_err(|e| format!("Failed creating wgpu surface for window: {e}"))?;
        let caps = surface.get_capabilities(&self.adapter);
        let format = if caps.formats.contains(&self.surface_format) {
            self.surface_format
        } else {
            caps.formats
                .iter()
                .copied()
                .find(|f| f.is_srgb())
                .unwrap_or(caps.formats[0])
        };
        let alpha_mode = caps.alpha_modes[0];

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&self.device, &config);
        Ok(build_window_viewport(Arc::clone(self), surface, config))
    }

    /// Returns a cached GPU atlas bundle for `key`, or decodes and uploads it once on miss.
    pub fn get_or_upload_atlas(
        &self,
        key: Option<&AssetFileKey>,
        decode_rgba: impl FnOnce() -> HashMap<String, (u32, u32, Vec<u8>)>,
    ) -> Arc<SharedGpuAtlas> {
        if let Some(k) = key {
            if let Some(existing) = self.asset_hub.get_gpu_atlas(k) {
                return existing;
            }
        }
        let decoded = decode_rgba();
        let mut textures = HashMap::with_capacity(decoded.len());
        for (name, (width, height, pixels)) in decoded {
            if width == 0 || height == 0 || pixels.is_empty() {
                continue;
            }
            let entry =
                upload_rgba_texture(&self.device, &self.queue, &name, width, height, &pixels);
            textures.insert(name, entry);
        }
        let atlas = Arc::new(SharedGpuAtlas { textures });
        if let Some(k) = key {
            self.asset_hub.insert_gpu_atlas(k.clone(), &atlas);
        }
        atlas
    }

    #[inline]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    #[inline]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    #[inline]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.surface_format
    }

    #[inline]
    pub fn depth_format(&self) -> wgpu::TextureFormat {
        DEPTH_FORMAT
    }

    #[inline]
    pub fn asset_hub(&self) -> &Arc<SharedAssetHub> {
        &self.asset_hub
    }
}

fn build_window_viewport(
    gpu: Arc<SharedGpuContext>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
) -> WindowViewport {
    let depth_view = create_depth_view(gpu.device(), config.width, config.height);
    let depth_picker = DepthPicker::new(gpu.device(), &depth_view);
    let egui_renderer = egui_wgpu::Renderer::new(
        gpu.device(),
        config.format,
        egui_wgpu::RendererOptions {
            depth_stencil_format: None,
            msaa_samples: 1,
            dithering: false,
            predictable_texture_filtering: false,
        },
    );
    let last_viewport_px = ViewportRectPx::full(config.width, config.height);
    WindowViewport {
        gpu,
        surface,
        config,
        depth_view,
        depth_picker,
        egui_renderer,
        last_inv_view_proj: None,
        last_viewport_px,
        has_rendered_depth: false,
    }
}

fn upload_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> GpuTextureEntry {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * width),
            rows_per_image: Some(height),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuTextureEntry {
        texture,
        view,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    #[test]
    fn shared_asset_hub_reuses_live_entries_and_reclaims_dropped_ones() {
        let hub = SharedAssetHub::new();
        let tmp =
            std::env::temp_dir().join(format!("mtk-gui-core-asset-key-{}.bin", std::process::id()));
        {
            let mut f = fs::File::create(&tmp).expect("create temp file");
            f.write_all(b"v1").expect("write v1");
        }
        let key1 = AssetFileKey::from_path(&tmp).expect("key1");

        let mut loads = 0usize;
        let a = hub.get_or_load_cpu(Some(&key1), || {
            loads += 1;
            String::from("payload-v1")
        });
        let b = hub.get_or_load_cpu(Some(&key1), || {
            loads += 1;
            String::from("payload-v1-dup")
        });
        assert_eq!(loads, 1);
        assert!(Arc::ptr_eq(&a, &b));

        // Dropping all strong references releases the weak cache entry.
        drop(a);
        drop(b);
        assert!(hub.get_cpu::<String>(&key1).is_none());

        // Modifying the file yields a distinct key (invalidates stale cache).
        {
            let mut f = fs::File::create(&tmp).expect("rewrite temp file");
            f.write_all(b"v2-longer").expect("write v2");
            let _ = f.set_modified(SystemTime::now() + Duration::from_secs(2));
        }
        let key2 = AssetFileKey::from_path(&tmp).expect("key2");
        assert_ne!(key1, key2);

        let _ = fs::remove_file(&tmp);
    }
}
