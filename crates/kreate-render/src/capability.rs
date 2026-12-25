//! What the GPU can be relied on to do.
//!
//! The plan requires this decided before any large-scene work starts, and the
//! reason is a specific failure: prototyping GPU-driven rendering on one machine
//! with one backend, then discovering a hundred call sites assume a feature
//! another platform does not have. `MULTI_DRAW_INDIRECT_COUNT` is absent on
//! Metal; bindless is a backend-conditional native feature; mesh shaders are
//! experimental at best. Any of them, adopted casually, makes macOS a rewrite.
//!
//! So capability is a **tier**, not a bag of feature flags, and the tier the
//! architecture targets is fixed in advance:
//!
//! | Tier | Needs | Used for |
//! |------|-------|----------|
//! | [`Tier::Portable`] | WebGPU core | The floor. Everything must work here. |
//! | [`Tier::ComputeDriven`] | Compute + `draw_indirect` + storage in the vertex stage | **The target.** |
//! | [`Tier::Native`] | Vulkan/DX12 extras — timestamps, pipeline caches | Optional accelerators. |
//! | [`Tier::Experimental`] | Mesh shaders and the like | Not used. |
//!
//! # Why compute-driven is the target and not something higher
//!
//! Everything the large-scene design needs is in that tier and available on
//! Vulkan, Metal, DX12 *and* WebGPU: a compute pass to cull, one
//! `draw_indirect` per material batch, and storage buffers readable from a
//! vertex shader. Culling a whole scene into a single indirect draw is
//! expressible with exactly that much — see the cluster design in the plan — and
//! it gets most of what a mesh-shader path would, with no portability risk.
//!
//! Anything above the target is an accelerator: allowed to make things faster
//! where present, never allowed to be the only way something works. That rule is
//! what this module exists to make checkable.

/// What a device can be relied on to do.
///
/// Ordered, so `tier >= Tier::ComputeDriven` is the question a caller usually
/// wants to ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// WebGPU core only. The floor every path must work at.
    Portable,
    /// Compute shaders, `draw_indirect`, and storage buffers in the vertex
    /// stage. **What the architecture targets on every platform.**
    ComputeDriven,
    /// Native extras: GPU timestamps, on-disk pipeline caches. Accelerators and
    /// diagnostics, never the only route.
    Native,
    /// Mesh shaders and friends. Deliberately unused — see the module docs.
    Experimental,
}

impl Tier {
    /// The tier the architecture is designed against.
    ///
    /// Named rather than inferred so that "we require this" is a statement in
    /// the code and not a pattern someone has to notice across twenty files.
    pub const TARGET: Tier = Tier::ComputeDriven;

    pub fn name(self) -> &'static str {
        match self {
            Tier::Portable => "portable",
            Tier::ComputeDriven => "compute-driven",
            Tier::Native => "native",
            Tier::Experimental => "experimental",
        }
    }
}

/// Rendering quality tier selected from adapter capabilities and limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QualityTier {
    /// Mobile / constrained GPU or software rasterizer (low VRAM & texture cap).
    Mobile,
    /// Integrated / baseline compute GPU.
    Medium,
    /// Dedicated desktop GPU without hardware ray queries.
    High,
    /// Dedicated desktop GPU with hardware ray queries (Vulkan/DX12/Metal RT).
    Ultra,
}

impl QualityTier {
    pub fn name(self) -> &'static str {
        match self {
            QualityTier::Mobile => "mobile",
            QualityTier::Medium => "medium",
            QualityTier::High => "high",
            QualityTier::Ultra => "ultra",
        }
    }
}

/// Concrete GPU budget and feature profile derived from [`Capabilities`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QualityProfile {
    pub tier: QualityTier,
    /// The most a material's picture is on a side, on the device: a larger
    /// one is halved, in light, until it is.
    pub max_texture_size: u32,
    /// The most bytes a scene's pictures take there together, before the
    /// largest of them are halved.
    pub texture_budget: u64,
    /// Recommended interactive resolution scale (`0.5..=1.0`).
    pub resolution_scale: f32,
    /// The most pixels of a finished render traced in one piece: what each
    /// takes, a hundred and twenty-eight bytes, is more than a small card has
    /// for a large picture, which is then made in bands.
    pub path_trace_pixels: u32,
    /// Whether screen-space reflections should default to enabled.
    pub ssr_enabled: bool,
    /// Whether screen-space GTAO should default to enabled.
    pub ao_enabled: bool,
}

/// What one adapter actually offers, and the tier that adds up to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub tier: Tier,
    /// Storage buffers readable from a vertex shader.
    ///
    /// Load-bearing, not a nicety: the wireframe, the vertex points and the id
    /// pass all build their primitives from storage rather than from vertex
    /// buffers, which is what makes a mesh's whole wireframe one draw call.
    pub storage_in_vertex_stage: bool,
    /// `draw_indirect`, which is WebGPU core.
    pub indirect_draw: bool,
    /// GPU timestamp queries, for per-pass timing.
    pub timestamps: bool,
    /// An on-disk pipeline cache, so shader compilation is paid once per install
    /// rather than once per launch.
    pub pipeline_cache: bool,
    /// Hardware ray-query acceleration (`EXPERIMENTAL_RAY_QUERY`).
    pub ray_query: bool,
    /// Non-uniform / bindless texture binding arrays.
    pub texture_binding_array: bool,
    /// Maximum 2D texture dimension supported by the device.
    pub max_texture_dimension_2d: u32,
    /// Maximum single storage buffer binding size in bytes.
    pub max_storage_buffer_binding_size: u64,
    /// True when the adapter reports a discrete GPU.
    pub discrete_gpu: bool,
    /// True when the adapter reports a CPU/software fallback.
    pub software_gpu: bool,
}

impl Capabilities {
    /// Reads what an adapter offers.
    pub fn of(adapter: &wgpu::Adapter) -> Self {
        let features = adapter.features();
        let limits = adapter.limits();
        let info = adapter.get_info();

        // Zero storage buffers in the vertex stage is the one core limit that can
        // legitimately be zero — WebGPU's own default minimum is zero — and it is
        // exactly what the overlays need. Worth asking about by name.
        let storage_in_vertex_stage = limits.max_storage_buffers_per_shader_stage >= 4;
        let indirect_draw = limits.max_compute_workgroup_size_x > 0;

        let timestamps = features.contains(wgpu::Features::TIMESTAMP_QUERY);
        let pipeline_cache = features.contains(wgpu::Features::PIPELINE_CACHE);
        let ray_query = features.contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY);
        let texture_binding_array = features.contains(wgpu::Features::TEXTURE_BINDING_ARRAY);
        let discrete_gpu = info.device_type == wgpu::DeviceType::DiscreteGpu;
        let software_gpu = info.device_type == wgpu::DeviceType::Cpu;

        let tier = if !storage_in_vertex_stage || !indirect_draw {
            Tier::Portable
        } else if timestamps || pipeline_cache || ray_query {
            Tier::Native
        } else {
            Tier::ComputeDriven
        };

        Self {
            tier,
            storage_in_vertex_stage,
            indirect_draw,
            timestamps,
            pipeline_cache,
            ray_query,
            texture_binding_array,
            max_texture_dimension_2d: limits.max_texture_dimension_2d,
            max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size,
            discrete_gpu,
            software_gpu,
        }
    }

    /// Selects a dynamic [`QualityProfile`] matching this adapter's hardware tier.
    pub fn quality_profile(&self) -> QualityProfile {
        let tier = if self.software_gpu
            || !self.meets_target()
            || self.max_texture_dimension_2d < 4096
            || self.max_storage_buffer_binding_size < (128 << 20)
        {
            QualityTier::Mobile
        } else if self.discrete_gpu && self.ray_query {
            QualityTier::Ultra
        } else if self.discrete_gpu {
            QualityTier::High
        } else {
            QualityTier::Medium
        };
        let cap = self.max_texture_dimension_2d.max(512);
        match tier {
            QualityTier::Ultra => QualityProfile {
                tier,
                max_texture_size: 4096.min(cap),
                texture_budget: 3 << 30,
                resolution_scale: 1.0,
                path_trace_pixels: 4_500_000,
                ssr_enabled: true,
                ao_enabled: true,
            },
            QualityTier::High => QualityProfile {
                tier,
                max_texture_size: 4096.min(cap),
                texture_budget: 3 << 30,
                resolution_scale: 1.0,
                path_trace_pixels: 4_500_000,
                ssr_enabled: true,
                ao_enabled: true,
            },
            QualityTier::Medium => QualityProfile {
                tier,
                max_texture_size: 2048.min(cap),
                texture_budget: 1 << 30,
                resolution_scale: 1.0,
                path_trace_pixels: 2_200_000,
                ssr_enabled: true,
                ao_enabled: true,
            },
            QualityTier::Mobile => QualityProfile {
                tier,
                max_texture_size: 1024.min(cap),
                texture_budget: 256 << 20,
                resolution_scale: 0.75,
                path_trace_pixels: 1_100_000,
                ssr_enabled: false,
                ao_enabled: false,
            },
        }
    }

    /// Whether this device reaches the tier the architecture targets.
    pub fn meets_target(&self) -> bool {
        self.tier >= Tier::TARGET
    }

    /// A one-line summary, for the log and the crash report.
    ///
    /// Worth having: "the model does not draw" arrives without the one fact that
    /// explains it, and a tier in the first line of a report saves a round trip.
    pub fn summary(&self) -> String {
        let mut extras: Vec<&str> = Vec::new();
        if self.timestamps {
            extras.push("timestamps");
        }
        if self.pipeline_cache {
            extras.push("pipeline-cache");
        }
        if self.ray_query {
            extras.push("ray-query");
        }
        if extras.is_empty() {
            return format!("tier {}", self.tier.name());
        }
        format!("tier {} (+{})", self.tier.name(), extras.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tiers_are_ordered_so_a_caller_can_ask_for_at_least() {
        assert!(Tier::Portable < Tier::ComputeDriven);
        assert!(Tier::ComputeDriven < Tier::Native);
        assert!(Tier::Native < Tier::Experimental);
    }

    #[test]
    fn the_target_is_compute_driven_on_every_platform() {
        // The decision this module exists to record. Everything the large-scene
        // design needs is in this tier and present on Vulkan, Metal, DX12 and
        // WebGPU; anything above it is an accelerator.
        assert_eq!(Tier::TARGET, Tier::ComputeDriven);
    }

    #[test]
    fn the_target_is_not_the_top_tier() {
        // If the target were the highest tier, the tiers would be doing no work:
        // the point is that mesh shaders and the rest sit *above* what anything
        // is allowed to require.
        assert!(Tier::TARGET < Tier::Experimental);
    }

    /// What a device that only meets the floor looks like.
    fn floor() -> Capabilities {
        Capabilities {
            tier: Tier::Portable,
            storage_in_vertex_stage: false,
            indirect_draw: true,
            timestamps: false,
            pipeline_cache: false,
            ray_query: false,
            texture_binding_array: false,
            max_texture_dimension_2d: 4096,
            max_storage_buffer_binding_size: 128 << 20,
            discrete_gpu: false,
            software_gpu: false,
        }
    }

    #[test]
    fn a_device_without_vertex_stage_storage_does_not_meet_the_target() {
        // The overlays build their primitives from storage buffers in the vertex
        // stage — the wireframe, the vertex points, the id pass. Without it they
        // have no route at all, so it is not an accelerator.
        assert!(!floor().meets_target());
    }

    #[test]
    fn native_extras_are_above_the_target_rather_than_required() {
        let native = Capabilities {
            tier: Tier::Native,
            storage_in_vertex_stage: true,
            indirect_draw: true,
            timestamps: true,
            pipeline_cache: true,
            ray_query: false,
            texture_binding_array: false,
            max_texture_dimension_2d: 8192,
            max_storage_buffer_binding_size: 256 << 20,
            discrete_gpu: true,
            software_gpu: false,
        };
        assert!(native.meets_target());

        let plain = Capabilities {
            tier: Tier::ComputeDriven,
            storage_in_vertex_stage: true,
            indirect_draw: true,
            timestamps: false,
            pipeline_cache: false,
            ray_query: false,
            texture_binding_array: false,
            max_texture_dimension_2d: 4096,
            max_storage_buffer_binding_size: 128 << 20,
            discrete_gpu: false,
            software_gpu: false,
        };
        assert!(
            plain.meets_target(),
            "a device with no native extras still has to be fully supported"
        );
    }

    #[test]
    fn the_summary_names_the_tier_and_what_is_extra() {
        assert_eq!(floor().summary(), "tier portable");

        let native = Capabilities {
            tier: Tier::Native,
            storage_in_vertex_stage: true,
            indirect_draw: true,
            timestamps: true,
            pipeline_cache: false,
            ray_query: false,
            texture_binding_array: false,
            max_texture_dimension_2d: 8192,
            max_storage_buffer_binding_size: 256 << 20,
            discrete_gpu: true,
            software_gpu: false,
        };
        assert_eq!(native.summary(), "tier native (+timestamps)");
    }

    #[test]
    fn phase5_quality_profile_tiers_discrete_rt_integrated_and_mobile() {
        let ultra = Capabilities {
            tier: Tier::Native,
            storage_in_vertex_stage: true,
            indirect_draw: true,
            timestamps: true,
            pipeline_cache: true,
            ray_query: true,
            texture_binding_array: true,
            max_texture_dimension_2d: 16384,
            max_storage_buffer_binding_size: 512 << 20,
            discrete_gpu: true,
            software_gpu: false,
        };
        let high = Capabilities {
            ray_query: false,
            ..ultra
        };
        let medium = Capabilities {
            discrete_gpu: false,
            ..high
        };
        let mobile = Capabilities {
            software_gpu: true,
            ..medium
        };
        assert_eq!(ultra.quality_profile().tier, QualityTier::Ultra);
        assert_eq!(ultra.quality_profile().max_texture_size, 4096);
        assert_eq!(high.quality_profile().tier, QualityTier::High);
        assert_eq!(medium.quality_profile().tier, QualityTier::Medium);
        assert_eq!(medium.quality_profile().max_texture_size, 2048);
        assert_eq!(mobile.quality_profile().tier, QualityTier::Mobile);
        assert_eq!(mobile.quality_profile().max_texture_size, 1024);
        assert!(!mobile.quality_profile().ssr_enabled);
    }
}
