//! The material tab's preview: one material on a ball, lit as the material
//! preview lights the viewport.
//!
//! A viewport of its own, and a small one. Showing a material on the model
//! means switching the whole scene to the preview's shading; this answers
//! "what is this made of" for one slot, or for a physical material before
//! it is chosen, without touching the view the user is working in.
//!
//! # Drawn when it changed, and until it settles
//!
//! The picture is kept: a frame whose material compiled to the same thing,
//! with the same images, in the same display, draws nothing. A new one
//! starts the viewport's running mean again and is drawn each frame until
//! the mean is full, which is the same sixteen frames a still view takes.

use std::sync::Arc;

use kreate_render::viewport::{Draw, MaterialSource, Plain, Viewport};
use kreate_render::{Camera, GpuMesh, Picture, RenderMeshCpu, ShadingMode};
use kreate_scene::document::MaterialId;
use kreate_scene::Document;

use crate::shell::materials::{stamps, MaterialsWindow, Shot, Stuff};

/// The picture's side, in pixels: twice the panel's, for a sharp ball on a
/// high-density screen.
pub const SIZE: u32 = 256;

/// The ball's radius, in metres. A finish is laid out in metres too, so this
/// is what says how coarse a grain looks: ten centimetres across shows a few
/// growth rings of oak, and a speckle of granite as stones.
const RADIUS: f32 = 0.05;

/// Geometry primitive shown in the material inspector preview ball.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewShape {
    #[default]
    Sphere,
    Shaderball,
    CadPart,
    Cloth,
    Torus,
}

impl PreviewShape {
    pub const ALL: [Self; 5] = [
        Self::Sphere,
        Self::Shaderball,
        Self::CadPart,
        Self::Cloth,
        Self::Torus,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Sphere => "preview-shape-sphere",
            Self::Shaderball => "preview-shape-shaderball",
            Self::CadPart => "preview-shape-cad-part",
            Self::Cloth => "preview-shape-cloth",
            Self::Torus => "preview-shape-torus",
        }
    }
}

/// Builds the procedural preview geometry for `shape` scaled to [`RADIUS`].
pub fn build_preview_mesh(shape: PreviewShape) -> kreate_mesh::MeshData {
    match shape {
        PreviewShape::Sphere => kreate_mesh::primitives::uv_sphere(RADIUS, 64, 32),
        PreviewShape::Torus => kreate_mesh::primitives::torus(RADIUS * 0.72, RADIUS * 0.30, 64, 32),
        PreviewShape::Shaderball => {
            // Sculpted studio shaderball: chamfered pedestal base, deep concave
            // cavity groove for grazing Fresnel & cavity shadows, and smooth
            // spherical crown.
            let r = RADIUS;
            let mut profile: Vec<(f32, f32)> = vec![
                (0.0, -0.88 * r),
                (0.68 * r, -0.88 * r),
                (0.74 * r, -0.82 * r),
                (0.74 * r, -0.66 * r),
                (0.62 * r, -0.58 * r),
                (0.56 * r, -0.44 * r),
                (0.68 * r, -0.34 * r),
            ];
            let steps = 24;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a =
                    -0.36 * std::f32::consts::FRAC_PI_2 + t * (1.36 * std::f32::consts::FRAC_PI_2);
                let (sa, ca) = a.sin_cos();
                let rad = (r * 0.96 * ca).max(0.0);
                let z = r * 0.14 + r * 0.86 * sa;
                profile.push((rad, z));
            }
            kreate_mesh::primitives::lathe(&profile, 64)
        }
        PreviewShape::CadPart => {
            // Precision chamfered mechanical flange with stepped collar and
            // recessed bore for reading metallic roughness, bevels, and brushed grain.
            let r = RADIUS;
            let profile: [(f32, f32); 17] = [
                (0.0, -0.55 * r),
                (0.92 * r, -0.55 * r),
                (1.00 * r, -0.47 * r),
                (1.00 * r, -0.14 * r),
                (0.92 * r, -0.06 * r),
                (0.74 * r, -0.06 * r),
                (0.70 * r, 0.00 * r),
                (0.70 * r, 0.42 * r),
                (0.62 * r, 0.50 * r),
                (0.46 * r, 0.50 * r),
                (0.42 * r, 0.46 * r),
                (0.42 * r, 0.14 * r),
                (0.36 * r, 0.08 * r),
                (0.24 * r, 0.08 * r),
                (0.20 * r, 0.12 * r),
                (0.18 * r, 0.30 * r),
                (0.0, 0.30 * r),
            ];
            kreate_mesh::primitives::lathe(&profile, 64)
        }
        PreviewShape::Cloth => {
            // Draped undulating cloth patch for velvet sheen, cloth micro-folds,
            // and anisotropic weave previewing.
            let (nx, ny) = (40u32, 40u32);
            let size = RADIUS * 2.1;
            let h = size * 0.5;
            let mut positions = Vec::with_capacity(((nx + 1) * (ny + 1)) as usize);
            for j in 0..=ny {
                let v = j as f32 / ny as f32;
                let y = -h + size * v;
                let yn = 2.0 * v - 1.0;
                for i in 0..=nx {
                    let u = i as f32 / nx as f32;
                    let x = -h + size * u;
                    let xn = 2.0 * u - 1.0;
                    let r2 = xn * xn + yn * yn;
                    let dome = (-r2 * 1.1).exp() * RADIUS * 0.45;
                    let folds = ((xn * 3.8 + yn * 1.6) * std::f32::consts::PI).sin()
                        * RADIUS
                        * 0.16
                        * (0.35 + 0.65 * (1.0 - (yn * 0.5).abs()));
                    let ripple =
                        ((yn * 2.5 - xn * 1.2) * std::f32::consts::PI).cos() * RADIUS * 0.07;
                    let z = dome + folds + ripple - RADIUS * 0.14;
                    positions.push(glam::Vec3::new(x, y, z));
                }
            }
            let vid = |i: u32, j: u32| j * (nx + 1) + i;
            let mut faces = Vec::with_capacity((nx * ny) as usize);
            let mut uvs = Vec::with_capacity((nx * ny * 4) as usize);
            let (fx, fy) = (1.0 / nx as f32, 1.0 / ny as f32);
            for j in 0..ny {
                for i in 0..nx {
                    faces.push(vec![
                        vid(i, j),
                        vid(i + 1, j),
                        vid(i + 1, j + 1),
                        vid(i, j + 1),
                    ]);
                    uvs.extend_from_slice(&[
                        glam::Vec2::new(i as f32 * fx, j as f32 * fy),
                        glam::Vec2::new((i + 1) as f32 * fx, j as f32 * fy),
                        glam::Vec2::new((i + 1) as f32 * fx, (j + 1) as f32 * fy),
                        glam::Vec2::new(i as f32 * fx, (j + 1) as f32 * fy),
                    ]);
                }
            }
            let mut mesh = kreate_mesh::MeshData::from_faces(positions, &faces);
            mesh.attributes_mut().insert(
                kreate_mesh::attribute::names::UV,
                kreate_mesh::attribute::Domain::Corner,
                kreate_mesh::attribute::AttrData::F32x2(uvs.into()),
            );
            mesh
        }
    }
}

/// What a preview is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewOf {
    /// A material of the document.
    Material(MaterialId),
    /// A physical material from the library, by its id, before it is chosen.
    Physical(&'static str),
}

/// What the picture was made of, to tell whether it needs making again.
#[derive(Clone, PartialEq)]
struct Drawn {
    of: PreviewOf,
    compiled: kreate_shader::Compiled,
    pictures: Vec<Arc<Picture>>,
    display: kreate_render::display::Display,
    shape: PreviewShape,
    room: kreate_render::studio::Preset,
    yaw_bits: u32,
    pitch_bits: u32,
}

pub struct MaterialPreview {
    /// The picture's side, in pixels.
    side: u32,
    viewport: Viewport,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The picture, as the interface draws it.
    pub id: egui::TextureId,
    ball: GpuMesh,
    camera: Camera,
    shape: PreviewShape,
    room: kreate_render::studio::Preset,
    yaw: f32,
    pitch: f32,
    mesh_uploaded: PreviewShape,
    room_uploaded: Option<kreate_render::studio::Preset>,
    drawn: Option<Drawn>,
}

impl MaterialPreview {
    /// Rendered into as sRGB and sampled as plain bytes, as the viewport's
    /// own picture is: see `ViewportTarget::SAMPLED_AS` in the application.
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
    const SAMPLED_AS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut egui_wgpu::Renderer,
    ) -> Self {
        Self::sized(device, queue, renderer, SIZE)
    }

    /// One that draws pictures of another size than the panel's.
    pub fn sized(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut egui_wgpu::Renderer,
        side: u32,
    ) -> Self {
        let texture = Self::empty(device, side, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampled = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(Self::SAMPLED_AS),
            ..Default::default()
        });
        let id = renderer.register_native_texture(device, &sampled, wgpu::FilterMode::Linear);
        let mut viewport = Viewport::new(device, Self::FORMAT, side, side);
        viewport.shading = ShadingMode::Material;
        viewport.show_grid = false;
        viewport.show_ground_shadow = false;
        viewport.show_wireframe = false;
        let ball = GpuMesh::upload(
            device,
            queue,
            &viewport.layouts,
            &RenderMeshCpu::extract(&build_preview_mesh(PreviewShape::Sphere)),
            glam::Vec4::ONE,
        );
        // The default view's three-quarter turn, close enough that the ball
        // fills most of the square.
        let camera = Camera {
            distance: 0.15,
            ..Camera::default()
        };
        Self {
            side,
            viewport,
            texture,
            view,
            id,
            ball,
            camera,
            shape: PreviewShape::Sphere,
            room: kreate_render::studio::Preset::Studio,
            yaw: 0.0,
            pitch: 0.0,
            mesh_uploaded: PreviewShape::Sphere,
            room_uploaded: None,
            drawn: None,
        }
    }

    /// Updates the preview shape, studio lighting room, and drag-orbit angles.
    pub fn configure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shape: PreviewShape,
        room: kreate_render::studio::Preset,
        yaw: f32,
        pitch: f32,
    ) {
        self.shape = shape;
        self.room = room;
        self.yaw = yaw;
        self.pitch = pitch.clamp(-1.15, 1.15);
        if self.mesh_uploaded != shape {
            self.ball = GpuMesh::upload(
                device,
                queue,
                &self.viewport.layouts,
                &RenderMeshCpu::extract(&build_preview_mesh(shape)),
                glam::Vec4::ONE,
            );
            self.mesh_uploaded = shape;
        }
        if self.room_uploaded != Some(room) {
            self.viewport.set_environment(
                device,
                queue,
                kreate_render::studio::WIDTH,
                kreate_render::studio::HEIGHT,
                &kreate_render::studio::equirect_of(room),
            );
            self.room_uploaded = Some(room);
        }
        let mut camera = Camera {
            distance: match shape {
                PreviewShape::Cloth => 0.175,
                PreviewShape::CadPart => 0.165,
                _ => 0.15,
            },
            ..Camera::default()
        };
        camera.orbit(self.yaw as f64, self.pitch as f64);
        self.camera = camera;
    }

    /// Has a new material's shader and images made on other threads from now
    /// on, the ball a plain one of its colour until they are there: for a
    /// window, which goes on meanwhile.
    pub fn build_aside(mut self) -> Self {
        self.viewport.build_aside = true;
        self
    }

    fn empty(device: &wgpu::Device, side: u32, also: wgpu::TextureUsages) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("material preview"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | also,
            view_formats: &[Self::SAMPLED_AS],
        })
    }

    /// The picture, for copying out.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// A copy of the picture that stays as it is when the next one is drawn,
    /// for the interface to show.
    pub fn keep(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &mut egui_wgpu::Renderer,
    ) -> egui::TextureId {
        let kept = Self::empty(device, self.side, wgpu::TextureUsages::COPY_DST);
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            kept.as_image_copy(),
            kept.size(),
        );
        let sampled = kept.create_view(&wgpu::TextureViewDescriptor {
            format: Some(Self::SAMPLED_AS),
            ..Default::default()
        });
        renderer.register_native_texture(device, &sampled, wgpu::FilterMode::Linear)
    }

    /// Whether the picture still has frames to add, or its material a shader
    /// or an image on its way.
    pub fn accumulating(&self) -> bool {
        self.viewport.accumulating() || self.viewport.dressing()
    }

    /// Draws `of` into the picture, if it is not already there. Returns
    /// whether it drew, so the caller knows to ask for another frame.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        doc: &Document,
        of: PreviewOf,
        view: kreate_math::ViewTransform,
    ) -> bool {
        let compiled = match of {
            PreviewOf::Material(id) => match doc.material(id) {
                Some(material) => crate::materials::compile_material(doc, material),
                None => return false,
            },
            PreviewOf::Physical(id) => match kreate_scene::material_library::find(id) {
                Some(entry) => crate::materials::compile_material(doc, &entry.material(id)),
                None => return false,
            },
        };
        let pictures = crate::materials::pictures_for(doc, &compiled);
        let studio = crate::scenelights::material_preview_in(self.camera.rotation, self.room);
        let display = kreate_render::display::Display {
            view,
            exposure: studio.exposure,
            white: [1.0; 3],
        };
        let now = Drawn {
            of,
            compiled,
            pictures,
            display,
            shape: self.shape,
            room: self.room,
            yaw_bits: self.yaw.to_bits(),
            pitch_bits: self.pitch.to_bits(),
        };
        let changed = self.drawn.as_ref() != Some(&now);
        if !changed && !self.accumulating() {
            return false;
        }
        if changed {
            let same_code = self.drawn.as_ref().is_some_and(|d| {
                d.compiled.wgsl == now.compiled.wgsl && d.pictures == now.pictures
            });
            let c = &now.compiled;
            if same_code {
                self.viewport.set_material_constants(queue, 0, &c.constants);
            } else {
                let plain = crate::materials::stand_in(c, &now.pictures);
                self.viewport.set_materials(
                    device,
                    queue,
                    &[MaterialSource {
                        wgsl: &c.wgsl,
                        constants: &c.constants,
                        pictures: &now.pictures,
                        meanwhile: Some(Plain {
                            wgsl: &plain.wgsl,
                            constants: &plain.constants,
                        }),
                    }],
                );
            }
            self.viewport.set_transmissive(&[c.transmission()]);
            self.viewport.set_cut_outs(&[c.may_cut()]);
            self.viewport.set_display(queue, now.display);
            if self.room_uploaded != Some(self.room) {
                self.viewport.set_environment(
                    device,
                    queue,
                    kreate_render::studio::WIDTH,
                    kreate_render::studio::HEIGHT,
                    &kreate_render::studio::equirect_of(self.room),
                );
                self.room_uploaded = Some(self.room);
            }
            self.viewport.restart_accumulation();
            self.drawn = Some(now);
        }
        // The studio as the material preview turns it for this view.
        self.viewport.set_world(studio.world);
        self.viewport.set_world_shape(queue, studio.yaw, 1.0);
        self.viewport
            .set_lights(device, queue, self.camera.eye(), &studio.lights);
        let mut draws = vec![Draw::new(&self.ball, glam::DAffine3::IDENTITY)];
        self.viewport
            .prepare(device, queue, &self.camera, &mut draws);
        self.viewport.render(encoder, &self.view, &draws);
        true
    }
}

/// Draws the Materials window's pictures of what is in this design and in My
/// Materials, one after another as they are looked at.
pub struct Shooter(MaterialPreview);

/// A picture's side, in pixels, and how often one is drawn into in a frame:
/// one takes sixteen to be smooth.
const SMALL: u32 = 128;
const DRAWS: usize = 6;

/// Goes on with the first picture the window wants, and hands over one that is
/// done. Whether there is more to do.
pub fn shoot(
    shooter: &mut Option<Shooter>,
    gpu: &kreate_render::Gpu,
    renderer: &mut egui_wgpu::Renderer,
    window: &mut MaterialsWindow,
    doc: &Document,
) -> bool {
    // Those of the last frame go in the next one: the interface that is about
    // to be drawn may have been laid out before they were given up.
    let gone = std::mem::replace(&mut window.fading, std::mem::take(&mut window.spent));
    for id in gone {
        renderer.free_texture(&id);
    }
    let Some(stuff) = window.wanted.first().copied() else {
        return false;
    };
    let Some(material) = window.material(doc, stuff) else {
        window.wanted.remove(0);
        return !window.wanted.is_empty();
    };
    let of = match stuff {
        Stuff::Own(id) | Stuff::Mine(id) => PreviewOf::Material(id),
        Stuff::Library(id) => PreviewOf::Physical(id),
    };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let Shooter(preview) = shooter.get_or_insert_with(|| {
        Shooter(MaterialPreview::sized(device, queue, renderer, SMALL).build_aside())
    });
    let encoder = || device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    let mut done = false;
    for _ in 0..DRAWS {
        let mut encoder = encoder();
        // As the library's pictures were made, whatever the view is shown in.
        let view = kreate_math::ViewTransform::AgX;
        let home = window.home(doc, stuff);
        let drew = preview.draw(device, queue, &mut encoder, home, of, view);
        queue.submit([encoder.finish()]);
        if !drew || !preview.accumulating() {
            done = true;
            break;
        }
    }
    if !done {
        return true;
    }
    let mut encoder = encoder();
    let texture = preview.keep(device, &mut encoder, renderer);
    queue.submit([encoder.finish()]);
    let stamps = stamps(window.home(doc, stuff), &material);
    let shot = Shot {
        texture,
        of: material,
        stamps,
    };
    let old = window.shots.insert(stuff, shot);
    window.spent.extend(old.map(|s| s.texture));
    window.wanted.remove(0);
    // One more frame, to show it.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_preview_shapes_build_valid_finite_meshes() {
        for shape in PreviewShape::ALL {
            let mesh = build_preview_mesh(shape);
            let cpu = RenderMeshCpu::extract(&mesh);
            assert!(
                !cpu.positions.is_empty() && !cpu.indices.is_empty(),
                "{shape:?} should produce non-empty geometry"
            );
            assert_eq!(cpu.positions.len(), cpu.normals.len());
            assert_eq!(cpu.positions.len(), cpu.uvs.len());
            assert!(
                cpu.positions
                    .iter()
                    .all(|p| p.0.iter().all(|c| c.is_finite()))
                    && cpu.uvs.iter().all(|uv| uv.iter().all(|c| c.is_finite())),
                "{shape:?} had non-finite vertex attribute"
            );
        }
    }
}
