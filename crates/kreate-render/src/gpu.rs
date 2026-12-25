//! Device selection and surface configuration.
//!
//! Two things here look like boilerplate and are not.
//!
//! **Adapter choice is a user-visible setting, not a default.** On a laptop with
//! both an integrated and a discrete GPU, silently landing on the integrated one
//! is a top-tier "your app is slow" support ticket, and `PowerPreference` alone
//! does not reliably prevent it. So adapters are enumerated, the choice is
//! overridable by name, and the executable also exports the vendor hint symbols
//! (see `apps/kreate`).
//!
//! **Frame latency is capped at 1.** wgpu defaults to 2, which costs 16-33 ms of
//! pure input lag for nothing on a tool that does little GPU work per frame.
//! Latency does not show up in an FPS counter: an application can sit at a solid
//! 144 fps and still feel terrible, and by the time that is noticed the causes
//! are spread across a dozen places.

use crate::capability::Capabilities;
use std::sync::{Mutex, PoisonError};
use wgpu::{Adapter, Device, Instance, Queue, Surface, SurfaceConfiguration};

/// Depth buffer format.
///
/// Float depth plus reversed-Z gives near-uniform precision in world space,
/// which is what lets one scene hold a 1 mm chamfer and a 10 km backdrop.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Depth comparison for reversed-Z. Depth *increases* toward the viewer, so
/// "closer" is `Greater`, and the depth buffer clears to 0.0 rather than 1.0.
pub const DEPTH_COMPARE: wgpu::CompareFunction = wgpu::CompareFunction::Greater;

/// Depth clear value for reversed-Z.
pub const DEPTH_CLEAR: f64 = 0.0;

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("no suitable GPU adapter found: {0}")]
    NoAdapter(String),
    #[error("could not create a device: {0}")]
    Device(String),
    #[error("the window cannot be drawn on: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
}

/// A human-readable description of one adapter, for the preferences UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterSummary {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub driver: String,
    pub is_discrete: bool,
}

impl AdapterSummary {
    /// Whether the path tracer can be used on this adapter. Not on
    /// Windows' software one (WARP, what a virtual machine or a remote
    /// desktop without a GPU has): it does not get through building the
    /// tracer's shader — hours, and gigabytes — and asked to, the program
    /// stood still. The raster passes run there as anywhere.
    pub fn can_path_trace(&self) -> bool {
        !(self.backend == "Dx12" && self.device_type == "Cpu")
    }

    fn from_info(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: format!("{:?}", info.backend),
            device_type: format!("{:?}", info.device_type),
            driver: if info.driver_info.is_empty() {
                info.driver.clone()
            } else {
                format!("{} ({})", info.driver, info.driver_info)
            },
            is_discrete: info.device_type == wgpu::DeviceType::DiscreteGpu,
        }
    }

    /// One-line form for logs and the adapter picker.
    pub fn describe(&self) -> String {
        format!("{} [{} / {}]", self.name, self.backend, self.device_type)
    }
}

/// How to pick a device.
#[derive(Clone, Debug)]
pub struct GpuOptions {
    pub backends: wgpu::Backends,
    /// Tie-breaker among otherwise equal adapters.
    ///
    /// Enabling several backends does not express a preference to wgpu: the same
    /// physical GPU is reported once per backend, and which one comes back is an
    /// implementation detail. Since the backend choice has real consequences for
    /// latency and tooling, it is ranked explicitly here rather than left to luck.
    pub preferred_backend: Option<wgpu::Backend>,
    pub power_preference: wgpu::PowerPreference,
    /// Exact adapter name from preferences. When it matches, it wins over
    /// `power_preference`; when it does not, selection falls back rather than
    /// failing, so a preferences file that outlives a hardware change still boots.
    pub adapter_name: Option<String>,
}

impl GpuOptions {
    /// The same with the preferred backend and no other, where there are
    /// others to leave out.
    ///
    /// Not when an adapter is asked for by name, which another backend may
    /// have, nor when `WGPU_BACKEND` says what to use: an instance goes by it
    /// whatever the options are.
    pub fn preferred_alone(&self) -> Option<Self> {
        let alone = wgpu::Backends::from(self.preferred_backend?);
        let others = self.backends != alone && self.backends.contains(alone);
        let left_to_us = self.adapter_name.is_none() && std::env::var_os("WGPU_BACKEND").is_none();
        (others && left_to_us).then(|| Self {
            backends: alone,
            ..self.clone()
        })
    }
}

impl Default for GpuOptions {
    fn default() -> Self {
        Self {
            // DX12 first on Windows: better flip-model present integration and
            // more predictable latency than the Vulkan path, with WARP available
            // as a fallback for support cases. Vulkan stays selectable.
            backends: if cfg!(windows) {
                wgpu::Backends::DX12 | wgpu::Backends::VULKAN
            } else {
                wgpu::Backends::PRIMARY
            },
            // DX12 on Windows: better flip-model present integration and more
            // predictable latency. Vulkan remains selectable and is often faster
            // on NVIDIA, with better capture tooling.
            preferred_backend: if cfg!(windows) {
                Some(wgpu::Backend::Dx12)
            } else {
                None
            },
            power_preference: wgpu::PowerPreference::HighPerformance,
            adapter_name: None,
        }
    }
}

/// Ranks an adapter; the highest score is selected.
///
/// Pure, so the policy can be tested without a GPU — which matters, because the
/// failure it prevents (an integrated GPU silently chosen on a hybrid laptop) is
/// invisible in code review and shows up as "the app is slow".
pub fn adapter_score(
    device_type: wgpu::DeviceType,
    backend: wgpu::Backend,
    opts: &GpuOptions,
) -> i32 {
    use wgpu::{DeviceType as D, PowerPreference as P};
    let class = match (opts.power_preference, device_type) {
        // Software rasterisation is a last resort under any preference: it is
        // correct but far too slow to model with.
        (_, D::Cpu) => 0,
        (P::LowPower, D::IntegratedGpu) => 400,
        (P::LowPower, D::DiscreteGpu) => 300,
        (_, D::DiscreteGpu) => 400,
        (_, D::IntegratedGpu) => 300,
        (_, D::VirtualGpu) => 200,
        (_, D::Other) => 100,
    };
    let backend_bonus = match opts.preferred_backend {
        Some(preferred) if preferred == backend => 50,
        _ => 0,
    };
    class + backend_bonus
}

/// Whether there is hardware behind an adapter, rather than the processor
/// doing a graphics card's work.
fn is_a_card(adapter: &Adapter) -> bool {
    adapter.get_info().device_type != wgpu::DeviceType::Cpu
}

/// The floor Kreate needs from a device.
///
/// Stated explicitly so an unsupported machine fails with a clear message rather
/// than with a buffer allocation error somewhere deep in a mesh upload.
pub fn minimum_limits() -> wgpu::Limits {
    wgpu::Limits {
        // One position array for a 10 M vertex mesh is 120 MB, and it is not the
        // only arena.
        max_buffer_size: 256 << 20,
        max_storage_buffer_binding_size: 128 << 20,
        // The viewport at high DPI, and the font atlas once CJK glyphs are in it.
        max_texture_dimension_2d: 8192,
        ..wgpu::Limits::downlevel_defaults()
    }
}

/// An initialised device. A clone is another hold on the same one: what a
/// render on a thread of its own draws with beside the window.
#[derive(Clone)]
pub struct Gpu {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
    pub info: AdapterSummary,
    /// What this device can be relied on to do — see [`crate::capability`].
    ///
    /// Held on the device rather than re-queried, so a fast path can ask
    /// cheaply and so the answer cannot drift between the check and the use.
    pub caps: Capabilities,
}

impl Gpu {
    /// The instance for these backends: the one there is, or the first.
    ///
    /// One for the whole program. `wgpu` tells two devices apart by the number
    /// each has in its instance, and every instance counts from nought: the
    /// first devices of two of them are `==`. What is kept for a device and
    /// found by it — its pictures, the shaders built for it — was handed to
    /// the other, which has none of that number, and ended the program.
    pub fn create_instance(opts: &GpuOptions) -> Instance {
        static MADE: Mutex<Vec<(wgpu::Backends, Instance)>> = Mutex::new(Vec::new());
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = opts.backends;
        // Honour WGPU_BACKEND and friends, so a support case can be told to set
        // one environment variable rather than rebuild.
        let desc = desc.with_env();
        let wanted = desc.backends;
        let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, instance)) = made.iter().find(|(of, _)| of.contains(wanted)) {
            return instance.clone();
        }
        let instance = Instance::new(desc);
        made.push((wanted, instance.clone()));
        instance
    }

    /// Brings a device up, and the surface `surface` makes of its instance to
    /// draw on: a window's, or none for pictures alone.
    ///
    /// The preferred backend is tried alone first. An instance loads the
    /// drivers of every backend it is made for, and Vulkan's take a second
    /// over it on a PC where DX12 is what gets picked in the end. The others
    /// are looked at where the preferred one has no graphics card to offer:
    /// a card that Vulkan has a driver for has one for DX12 too, so none is
    /// overlooked.
    pub async fn start<'w>(
        opts: &GpuOptions,
        surface: impl Fn(&Instance) -> Result<Option<Surface<'w>>, wgpu::CreateSurfaceError>,
    ) -> Result<(Self, Option<Surface<'w>>), GpuError> {
        if let Some(alone) = opts.preferred_alone() {
            let instance = Self::create_instance(&alone);
            let found = match surface(&instance) {
                Ok(surface) => Self::pick_adapter(&instance, &alone, surface.as_ref())
                    .await
                    .map(|adapter| (adapter, surface)),
                Err(e) => Err(e.into()),
            };
            match found {
                Ok((adapter, surface)) if is_a_card(&adapter) => {
                    match Self::on(instance, adapter).await {
                        Ok(gpu) => return Ok((gpu, surface)),
                        Err(e) => tracing::warn!("looking for another graphics device: {e}"),
                    }
                }
                Ok(_) => tracing::info!("no graphics card on the preferred backend"),
                Err(e) => tracing::warn!("looking for another graphics device: {e}"),
            }
        }
        let instance = Self::create_instance(opts);
        let surface = surface(&instance)?;
        let gpu = Self::new(instance, opts, surface.as_ref()).await?;
        Ok((gpu, surface))
    }

    /// Every adapter the instance can see, for the preferences picker.
    pub async fn enumerate(instance: &Instance, opts: &GpuOptions) -> Vec<AdapterSummary> {
        instance
            .enumerate_adapters(opts.backends)
            .await
            .iter()
            .map(|a| AdapterSummary::from_info(&a.get_info()))
            .collect()
    }

    /// Initialises a device on an existing instance.
    ///
    /// The instance is passed in rather than created here because a surface
    /// belongs to the instance that made it. Creating a second instance
    /// internally would mean the adapter and the surface came from different
    /// instances, and the surface would be invalidated the moment the caller's
    /// instance went out of scope — which fails at the first draw with a
    /// bewildering "adapter does not exist".
    pub async fn new(
        instance: Instance,
        opts: &GpuOptions,
        compatible_surface: Option<&Surface<'_>>,
    ) -> Result<Self, GpuError> {
        let adapter = Self::pick_adapter(&instance, opts, compatible_surface).await?;
        Self::on(instance, adapter).await
    }

    /// Initialises a device on `adapter`, one of `instance`'s.
    async fn on(instance: Instance, adapter: Adapter) -> Result<Self, GpuError> {
        let info = AdapterSummary::from_info(&adapter.get_info());
        tracing::info!(adapter = %info.describe(), driver = %info.driver, "selected GPU");

        let available = adapter.limits();
        if !minimum_limits().check_limits(&available) {
            return Err(GpuError::Device(format!(
                "{} does not meet Kreate's minimum limits",
                info.describe()
            )));
        }

        // Read the tier before the device exists, so a machine that cannot run
        // the renderer says so in the first line of the log rather than by
        // drawing nothing. The tier is a fact about the adapter, not about the
        // device we are about to ask for.
        let caps = crate::capability::Capabilities::of(&adapter);
        tracing::info!(capability = %caps.summary(), "GPU capability");
        if !caps.meets_target() {
            tracing::warn!(
                "{} is below the compute-driven tier the renderer targets;                  overlays and picking need storage buffers in the vertex stage",
                info.describe()
            );
        }

        let ray_queries = if adapter
            .features()
            .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
            && std::env::var("KREATE_RAY_QUERY").map_or(true, |v| v != "0")
        {
            wgpu::Features::EXPERIMENTAL_RAY_QUERY
        } else {
            wgpu::Features::empty()
        };
        // And its clock, for how much a view can be given to trace: see
        // `Viewport::path_trace_seconds`.
        let clock = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        // Textures by number, for the path tracer to read the materials'
        // pictures where they are. Not of Metal, where it has not been tried:
        // the tracer makes itself copies there, as on any device without.
        let numbered = match adapter.get_info().backend {
            wgpu::Backend::Dx12 | wgpu::Backend::Vulkan
                if adapter
                    .features()
                    .contains(crate::pathtrace::PICTURES_BY_NUMBER) =>
            {
                crate::pathtrace::PICTURES_BY_NUMBER
            }
            _ => wgpu::Features::empty(),
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("kreate device"),
                // Deliberately the baseline. The renderer is designed to need
                // only compute plus a single indirect draw, which exists on
                // Vulkan, Metal and DX12 alike. Anything beyond that is an
                // optional accelerator, never a load-bearing assumption, or
                // macOS quietly becomes a second-class target.
                //
                // Ray queries are one such: the path tracer asks them where
                // the device has them and walks its own trees where not.
                // They are marked experimental in `wgpu`, so the token is
                // given only with them, and `KREATE_RAY_QUERY=0` keeps them
                // off altogether.
                required_features: ray_queries | clock | numbered,
                experimental_features: if ray_queries.is_empty() {
                    wgpu::ExperimentalFeatures::disabled()
                } else {
                    // SAFETY: only ray queries are asked for under the
                    // token, and the path tracer is the only user; its
                    // shader-walked path is the same scene and is what the
                    // tests compare it against.
                    unsafe { wgpu::ExperimentalFeatures::enabled() }
                },
                // What the hardware actually offers, not the WebGPU default,
                // which caps buffers at 256 MiB. Capping ourselves there would
                // limit scene size for no portability gain — portability is
                // about features, not about refusing memory that exists.
                required_limits: adapter.limits(),
                memory_hints: if cfg!(target_os = "android") {
                    wgpu::MemoryHints::MemoryUsage
                } else {
                    wgpu::MemoryHints::Performance
                },
                ..Default::default()
            })
            .await
            .map_err(|e| GpuError::Device(e.to_string()))?;

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            info,
            caps,
        })
    }

    async fn pick_adapter(
        instance: &Instance,
        opts: &GpuOptions,
        compatible_surface: Option<&Surface<'_>>,
    ) -> Result<Adapter, GpuError> {
        if let Some(wanted) = &opts.adapter_name {
            let adapters = instance.enumerate_adapters(opts.backends).await;
            if let Some(found) = adapters.into_iter().find(|a| &a.get_info().name == wanted) {
                return Ok(found);
            }
            // The saved adapter is gone: a driver update, an external GPU
            // unplugged, a different machine. Warn and fall through rather than
            // refusing to start.
            tracing::warn!(
                requested = %wanted,
                "preferred GPU not found; falling back to automatic selection"
            );
        }

        // Score every adapter rather than delegating to request_adapter, so the
        // choice is explainable and testable. Ties keep enumeration order, which
        // makes selection deterministic across runs.
        let adapters = instance.enumerate_adapters(opts.backends).await;
        let best = adapters
            .into_iter()
            // `is_surface_supported` rather than inspecting capabilities:
            // `get_capabilities` panics for an adapter that cannot present to the
            // surface at all, which on a hybrid machine is most of them.
            .filter(|a| match compatible_surface {
                Some(surface) => a.is_surface_supported(surface),
                None => true,
            })
            .max_by_key(|a| {
                let info = a.get_info();
                adapter_score(info.device_type, info.backend, opts)
            });

        match best {
            Some(a) => Ok(a),
            None => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: opts.power_preference,
                    force_fallback_adapter: false,
                    compatible_surface,
                })
                .await
                .map_err(|e| GpuError::NoAdapter(e.to_string())),
        }
    }
}

/// Chooses a present mode, preferring low latency while a user is interacting.
///
/// `Mailbox` shows the newest finished frame and discards the rest, which is the
/// best latency available without tearing. `Immediate` tears but is lower still.
/// `Fifo` is the only universally supported mode and is what an idle window
/// should sit on, since it does not spin the GPU.
pub fn choose_present_mode(
    surface: &Surface<'_>,
    adapter: &Adapter,
    interactive: bool,
) -> wgpu::PresentMode {
    let caps = surface.get_capabilities(adapter);
    let supports = |m: wgpu::PresentMode| caps.present_modes.contains(&m);
    if interactive {
        if supports(wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        }
    } else {
        wgpu::PresentMode::Fifo
    }
}

/// Builds a surface configuration with the latency cap applied.
///
/// Prefers a non-sRGB view format and does the linear-to-sRGB conversion in the
/// shader, so tonemapping stays explicit and visible instead of being hidden in
/// a format choice.
pub fn surface_config(
    surface: &Surface<'_>,
    adapter: &Adapter,
    width: u32,
    height: u32,
) -> SurfaceConfiguration {
    let caps = surface.get_capabilities(adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(caps.formats[0]);
    SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        // A zero-sized surface is invalid and happens routinely while a window
        // is being resized or minimised.
        width: width.max(1),
        height: height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        // Desktop tools cap latency at 1; Android SurfaceFlinger + Vulkan Fifo
        // benefits from 2 frames in flight to avoid 60→30 Hz pacing drops.
        desired_maximum_frame_latency: if cfg!(target_os = "android") { 2 } else { 1 },
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
    }
}

/// Creates the depth texture for a viewport.
///
/// Sizes are clamped to the device's limits rather than passed through. A
/// viewport size is ultimately derived from a window rectangle and a DPI factor,
/// so a value that is zero, negative-turned-huge by a cast, or simply larger than
/// the hardware allows is reachable from ordinary interaction. Unclamped, that
/// surfaces as `Texture with 'depth' label is invalid` at the *view*, several
/// steps from the cause, and takes the device down with it.
pub fn create_depth_texture(device: &Device, width: u32, height: u32) -> wgpu::TextureView {
    let max = device.limits().max_texture_dimension_2d;
    let (width, height) = (width.clamp(1, max), height.clamp(1, max));
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            // Copyable: a render reads the depth out as its Z pass, and the
            // lit pass's is what its contact shadows march through.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The depth-stencil state for a pass that writes depth, in reversed-Z.
pub fn depth_write_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(DEPTH_COMPARE),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

/// The state for a pass whose depth may be there already, drawn by a pass
/// before it: what is as near as that is drawn too.
///
/// Of two things in the same place the last one drawn stays, where
/// [`depth_write_state`] keeps the first; who draws with this goes through
/// them from the last to the first, so that the same one is seen.
pub fn depth_primed_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
        ..depth_write_state()
    }
}

/// The depth-stencil state for an overlay: tests against depth but does not
/// write, so overlays layer by draw order rather than fighting each other.
pub fn depth_read_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(false),
        depth_compare: Some(DEPTH_COMPARE),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

/// The depth-stencil state for a pass that ignores depth entirely.
///
/// What makes x-ray picking two lines rather than a second code path: with
/// `Always` an occluded element still writes its id, so a see-through mode
/// selects what it shows. The same shader, a different pipeline.
///
/// Also what the background draws with, and there for a reason worth writing
/// down: reversed-Z clears the buffer to zero and the far plane *is* zero, so
/// a background written at the far plane and compared `Greater` fails against
/// the clear it was drawn onto — the whole frame comes back black. Found by
/// the end-to-end test, which is the only one that looks at a picture. Nothing
/// is lost by not writing, because the background is drawn first and has
/// nothing behind it.
pub fn depth_ignore_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_z_constants_are_consistent() {
        // These three must agree or the depth test silently rejects everything:
        // clearing to 0 with a `Greater` test means "nothing has been drawn yet".
        assert_eq!(DEPTH_CLEAR, 0.0);
        assert_eq!(DEPTH_COMPARE, wgpu::CompareFunction::Greater);
        assert_eq!(DEPTH_FORMAT, wgpu::TextureFormat::Depth32Float);
    }

    #[test]
    fn overlay_state_reads_but_does_not_write_depth() {
        let s = depth_read_state();
        assert_eq!(s.depth_write_enabled, Some(false));
        assert_eq!(s.depth_compare, Some(DEPTH_COMPARE));
        assert_eq!(depth_write_state().depth_write_enabled, Some(true));
    }

    #[test]
    fn default_options_prefer_the_discrete_gpu() {
        let o = GpuOptions::default();
        assert_eq!(o.power_preference, wgpu::PowerPreference::HighPerformance);
        assert!(o.adapter_name.is_none());
    }

    fn opts(pref: wgpu::PowerPreference, backend: Option<wgpu::Backend>) -> GpuOptions {
        GpuOptions {
            power_preference: pref,
            preferred_backend: backend,
            ..Default::default()
        }
    }

    #[test]
    fn discrete_beats_integrated_on_a_hybrid_laptop() {
        // The exact situation on the development machine: the same two GPUs show
        // up under both Vulkan and DX12, and picking the Intel one is the single
        // most common cause of "your app is slow".
        let o = opts(
            wgpu::PowerPreference::HighPerformance,
            Some(wgpu::Backend::Dx12),
        );
        let discrete_vk = adapter_score(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Vulkan, &o);
        let integrated_dx = adapter_score(wgpu::DeviceType::IntegratedGpu, wgpu::Backend::Dx12, &o);
        assert!(
            discrete_vk > integrated_dx,
            "the discrete GPU must win even when the integrated one is on the preferred backend"
        );
    }

    #[test]
    fn the_preferred_backend_breaks_ties_between_equal_gpus() {
        let o = opts(
            wgpu::PowerPreference::HighPerformance,
            Some(wgpu::Backend::Dx12),
        );
        let dx = adapter_score(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Dx12, &o);
        let vk = adapter_score(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Vulkan, &o);
        assert!(dx > vk, "same GPU, preferred backend should win");
    }

    #[test]
    fn low_power_prefers_the_integrated_gpu() {
        let o = opts(wgpu::PowerPreference::LowPower, None);
        assert!(
            adapter_score(wgpu::DeviceType::IntegratedGpu, wgpu::Backend::Vulkan, &o)
                > adapter_score(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Vulkan, &o)
        );
    }

    #[test]
    fn software_rendering_is_always_last() {
        for pref in [
            wgpu::PowerPreference::HighPerformance,
            wgpu::PowerPreference::LowPower,
        ] {
            let o = opts(pref, Some(wgpu::Backend::Dx12));
            let cpu = adapter_score(wgpu::DeviceType::Cpu, wgpu::Backend::Dx12, &o);
            for dt in [
                wgpu::DeviceType::DiscreteGpu,
                wgpu::DeviceType::IntegratedGpu,
                wgpu::DeviceType::VirtualGpu,
                wgpu::DeviceType::Other,
            ] {
                assert!(
                    adapter_score(dt, wgpu::Backend::Vulkan, &o) > cpu,
                    "{dt:?} should outrank software rendering"
                );
            }
        }
    }

    #[test]
    fn minimum_limits_allow_a_large_mesh() {
        // A 10 M vertex position array is 120 MB; the floor must clear it with
        // room for the other arenas.
        let l = minimum_limits();
        assert!(l.max_buffer_size >= 256 << 20);
        assert!(l.max_storage_buffer_binding_size >= 128 << 20);
    }

    #[test]
    fn windows_defaults_include_dx12_and_vulkan() {
        let o = GpuOptions::default();
        if cfg!(windows) {
            assert!(o.backends.contains(wgpu::Backends::DX12));
            assert!(
                o.backends.contains(wgpu::Backends::VULKAN),
                "Vulkan must stay available; it is often faster on NVIDIA and has better tooling"
            );
        }
    }

    /// The preferred backend goes first by itself, unless somebody asked for
    /// something in particular.
    #[test]
    fn the_preferred_backend_is_tried_alone_unless_told_what_to_use() {
        if std::env::var_os("WGPU_BACKEND").is_some() {
            assert!(GpuOptions::default().preferred_alone().is_none());
            return;
        }
        let both = GpuOptions {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            preferred_backend: Some(wgpu::Backend::Dx12),
            ..Default::default()
        };
        let alone = both.preferred_alone().expect("there is one to leave out");
        assert_eq!(alone.backends, wgpu::Backends::DX12);
        assert_eq!(alone.power_preference, both.power_preference);
        // Nothing left to leave out, and none preferred.
        assert!(alone.preferred_alone().is_none());
        let none = GpuOptions {
            preferred_backend: None,
            ..both.clone()
        };
        assert!(none.preferred_alone().is_none());
        // An adapter by name may be another backend's.
        let named = GpuOptions {
            adapter_name: Some("Test GPU".into()),
            ..both
        };
        assert!(named.preferred_alone().is_none());
    }

    /// Two devices at once, as tests beside one another have them, are not
    /// taken for one: what is kept for a device is found by it.
    #[test]
    fn two_devices_are_told_apart() {
        let open = || {
            let opts = GpuOptions::default();
            let instance = Gpu::create_instance(&opts);
            pollster::block_on(Gpu::new(instance, &opts, None)).ok()
        };
        let (Some(one), Some(other)) = (open(), open()) else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        assert!(one.device != other.device, "one device, and there are two");
        assert!(one.device == one.device.clone());
    }

    #[test]
    fn adapter_summary_describes_itself() {
        let s = AdapterSummary {
            name: "Test GPU".into(),
            backend: "Dx12".into(),
            device_type: "DiscreteGpu".into(),
            driver: "1.0".into(),
            is_discrete: true,
        };
        assert_eq!(s.describe(), "Test GPU [Dx12 / DiscreteGpu]");
    }
}
