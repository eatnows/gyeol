//! Text: shaping and rasterizing with cosmic-text, drawn from a glyph atlas texture.
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use cosmic_text::{CacheKey, FontSystem, SwashCache, SwashContent};

use crate::{gpu::GrowBuffer, scene::Text, shaper::Shaper};

/// The atlas's side when the renderer starts; it grows when one frame needs more.
const ATLAS_SIZE: u32 = 2048;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    pos: [f32; 2],
    size: [f32; 2],
    uv_pos: [f32; 2],
    uv_size: [f32; 2],
    color: [f32; 4],
    transform: [f32; 4],
}

/// Where a rasterized glyph lives in the atlas, and how it sits relative to its pen position.
#[derive(Clone, Copy)]
struct GlyphSlot {
    uv_pos: [f32; 2],
    uv_size: [f32; 2],
    size: [f32; 2],
    left: i32,
    top: i32,
}

/// Packs glyph bitmaps into a square of side `size` in rows ("shelves"), a pixel apart.
struct Shelves {
    size: u32,
    x: u32,
    y: u32,
    row_height: u32,
}

impl Shelves {
    fn new(size: u32) -> Self {
        Shelves {
            size,
            x: 0,
            y: 0,
            row_height: 0,
        }
    }

    /// Where a `w` by `h` bitmap goes, or `None` (changing nothing) when there is no room for it.
    fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (mut x, mut y, mut row_height) = (self.x, self.y, self.row_height);
        if x + w + 1 > self.size {
            (x, y, row_height) = (0, y + row_height + 1, 0);
        }
        if y + h + 1 > self.size || w + 1 > self.size {
            return None;
        }
        (self.x, self.y, self.row_height) = (x + w + 1, y, row_height.max(h));
        Some((x, y))
    }
}

/// What to do when a glyph finds no room in the atlas.
#[derive(Debug, PartialEq)]
enum OnFull {
    /// Empty the atlas, which drops the glyphs of earlier frames, and prepare the frame again.
    Clear,
    /// The frame alone does not fit: move to an atlas of this side and prepare the frame again.
    Grow(u32),
    /// The frame does not fit the largest atlas: go on without this glyph.
    Skip,
}

/// `cleared` is whether this frame has emptied the atlas already; `max` is the device's limit.
/// Clearing happens once and growing at most up to `max`, so a frame is restarted a bounded number
/// of times.
fn on_full(cleared: bool, size: u32, max: u32) -> OnFull {
    if !cleared {
        OnFull::Clear
    } else if size < max {
        OnFull::Grow(size.saturating_mul(2).min(max))
    } else {
        // ponytail: a single frame past the device limit clears on every frame; evict by use if a
        // real app ever draws that many glyphs.
        OnFull::Skip
    }
}

/// The atlas texture, what binds it to the shader, and where the next glyph goes.
struct Atlas {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    shelves: Shelves,
}

impl Atlas {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        size: u32,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gyeol glyph atlas"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gyeol atlas group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Atlas {
            texture,
            group,
            shelves: Shelves::new(size),
        }
    }
}

pub(crate) struct TextSystem {
    swash: SwashCache,
    atlas: Atlas,
    glyphs: HashMap<CacheKey, Option<GlyphSlot>>,
    pipeline: wgpu::RenderPipeline,
    atlas_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    instances: GrowBuffer,
    /// How many times a full atlas was emptied.
    #[cfg(test)]
    clears: u32,
}

impl TextSystem {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        // Glyph quads land on whole device pixels, so sampling must not blur them.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let atlas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gyeol atlas layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gyeol text shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("text.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gyeol text layout"),
            bind_group_layouts: &[Some(globals_layout), Some(&atlas_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gyeol text pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GlyphInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32x2, 4 => Float32x4, 5 => Float32x4
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        TextSystem {
            swash: SwashCache::new(),
            atlas: Atlas::new(device, &atlas_layout, &sampler, ATLAS_SIZE),
            glyphs: HashMap::new(),
            pipeline,
            atlas_layout,
            sampler,
            instances: GrowBuffer::new(device, wgpu::BufferUsages::VERTEX),
            #[cfg(test)]
            clears: 0,
        }
    }

    /// Leaves no room in the atlas, as if other glyphs had taken all of it.
    #[cfg(test)]
    pub fn exhaust_atlas(&mut self) {
        self.atlas.shelves.y = self.atlas.shelves.size;
    }

    /// The atlas's side, and how many times it was emptied.
    #[cfg(test)]
    pub fn atlas_stats(&self) -> (u32, u32) {
        (self.atlas.shelves.size, self.clears)
    }

    /// Rasterizes glyphs not yet in the atlas and uploads this frame's glyph quads. Returns, for each
    /// text in order, the range of glyph instances that draws it.
    pub fn prepare<'a>(
        &mut self,
        shaper: &mut Shaper,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texts: impl Iterator<Item = &'a Text>,
        scale: f32,
    ) -> Vec<std::ops::Range<u32>> {
        let texts: Vec<&Text> = texts.collect();
        let max = device.limits().max_texture_dimension_2d;
        let mut out: Vec<GlyphInstance> = Vec::new();
        let mut ranges = Vec::new();
        let mut cleared = false;

        // Every upload lands before the frame is drawn, so once room is reused, glyphs placed
        // earlier in this frame would show something else: the whole frame starts over instead.
        'frame: loop {
            out.clear();
            ranges.clear();
            for &text in &texts {
                let first = out.len() as u32;
                let (buffer, font_system) = shaper.buffer_and_fonts_wrapped(
                    &text.content,
                    &text.spans,
                    text.font(),
                    text.wrap_width,
                );
                for run in buffer.layout_runs() {
                    // The baseline sits on a whole device pixel so glyphs stay crisp.
                    let baseline = ((text.origin.1 + run.line_y) * scale).round();
                    for glyph in run.glyphs {
                        let physical = glyph.physical((text.origin.0 * scale, baseline), scale);
                        let slot = slot_for(
                            physical.cache_key,
                            &mut self.glyphs,
                            &mut self.swash,
                            font_system,
                            &mut self.atlas,
                            queue,
                            max,
                        );
                        let slot = match slot {
                            Ok(slot) => slot,
                            Err(Full) => {
                                let size = self.atlas.shelves.size;
                                let side = match on_full(cleared, size, max) {
                                    OnFull::Clear => {
                                        cleared = true;
                                        #[cfg(test)]
                                        {
                                            self.clears += 1;
                                        }
                                        Some(size)
                                    }
                                    OnFull::Grow(side) => Some(side),
                                    OnFull::Skip => None,
                                };
                                // Emptying also takes a new, zeroed texture: old glyphs left in
                                // the gaps would show at the edges of scaled text.
                                if let Some(side) = side {
                                    self.atlas =
                                        Atlas::new(device, &self.atlas_layout, &self.sampler, side);
                                    self.glyphs.clear();
                                    continue 'frame;
                                }
                                None
                            }
                        };
                        let Some(slot) = slot else {
                            continue;
                        };
                        out.push(GlyphInstance {
                            pos: [
                                (physical.x + slot.left) as f32 / scale,
                                (physical.y - slot.top) as f32 / scale,
                            ],
                            size: [slot.size[0] / scale, slot.size[1] / scale],
                            uv_pos: slot.uv_pos,
                            uv_size: slot.uv_size,
                            color: text
                                .spans
                                .get(glyph.metadata)
                                .and_then(|span| span.color)
                                .unwrap_or(text.color)
                                .to_array(),
                            transform: text.transform.to_array(),
                        });
                    }
                }
                ranges.push(first..out.len() as u32);
            }
            break;
        }

        self.instances
            .write(device, queue, bytemuck::cast_slice(&out));
        ranges
    }

    /// Draws the glyph instances in `range` (as returned by [`TextSystem::prepare`]).
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        globals: &wgpu::BindGroup,
        range: std::ops::Range<u32>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.atlas.group, &[]);
        pass.set_vertex_buffer(0, self.instances.buffer.slice(..));
        pass.draw(0..6, range);
    }
}

/// The atlas has no room for a glyph.
struct Full;

/// The atlas slot for a glyph, rasterizing and uploading it on first use. `None` for glyphs with no
/// coverage bitmap (spaces, and color glyphs such as emoji, which are not drawn yet) and for ones
/// larger than any atlas of side `max` could hold. Running out of room is not remembered.
fn slot_for(
    key: CacheKey,
    glyphs: &mut HashMap<CacheKey, Option<GlyphSlot>>,
    swash: &mut SwashCache,
    font_system: &mut FontSystem,
    atlas: &mut Atlas,
    queue: &wgpu::Queue,
    max: u32,
) -> Result<Option<GlyphSlot>, Full> {
    if let Some(slot) = glyphs.get(&key) {
        return Ok(*slot);
    }
    let image = swash.get_image(font_system, key).as_ref().filter(|image| {
        let (w, h) = (image.placement.width, image.placement.height);
        image.content == SwashContent::Mask && w > 0 && h > 0 && w < max && h < max
    });
    let Some(image) = image else {
        glyphs.insert(key, None);
        return Ok(None);
    };
    let (w, h) = (image.placement.width, image.placement.height);
    let (x, y) = atlas.shelves.allocate(w, h).ok_or(Full)?;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &atlas.texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &image.data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let s = atlas.shelves.size as f32;
    let slot = GlyphSlot {
        uv_pos: [x as f32 / s, y as f32 / s],
        uv_size: [w as f32 / s, h as f32 / s],
        size: [w as f32, h as f32],
        left: image.placement.left,
        top: image.placement.top,
    };
    glyphs.insert(key, Some(slot));
    Ok(Some(slot))
}

#[cfg(test)]
mod tests {
    use super::{ATLAS_SIZE, OnFull, Shelves, on_full};
    use crate::{
        renderer::Renderer,
        scene::{Color, Scene, Text, Transform},
        shaper::Shaper,
    };

    /// A renderer, or `None` (with a note) on a machine with no GPU adapter.
    fn renderer(side: u32) -> Option<Renderer> {
        match Renderer::offscreen((side as f32, side as f32), 1.) {
            Ok(renderer) => Some(renderer),
            Err(e) => {
                eprintln!("skipping, no GPU to render with: {e}");
                None
            }
        }
    }

    /// The `n`th Hangul syllable: as many different glyphs as a test wants.
    fn syllable(n: u32) -> char {
        char::from_u32(0xac00 + n).unwrap()
    }

    /// One text per glyph, `columns` to a row, in square cells `cell` pixels wide.
    fn grid(glyphs: std::ops::Range<u32>, size: f32, columns: u32, cell: u32) -> Scene {
        let mut scene = Scene::default();
        for (i, n) in glyphs.enumerate() {
            let i = i as u32;
            let at = ((i % columns * cell) as f32, (i / columns * cell) as f32);
            scene.push_text(Text::new(at, syllable(n).to_string(), size, Color::hex(0)));
        }
        scene
    }

    fn has_ink(image: &[u8]) -> bool {
        image.chunks(4).any(|px| px[3] != 0)
    }

    /// Draws `scene` on `used`, and checks it against a renderer that has drawn nothing before.
    fn assert_drawn_like_new(used: &mut Renderer, side: u32, scene: &Scene, shaper: &mut Shaper) {
        let expected = renderer(side).unwrap().render_to_image(scene, shaper);
        assert!(has_ink(&expected));
        assert!(
            used.render_to_image(scene, shaper) == expected,
            "the used renderer drew something else"
        );
    }

    #[test]
    fn new_glyphs_keep_being_drawn_after_many_frames_fill_the_atlas() {
        let Some(mut used) = renderer(1300) else {
            return;
        };
        let mut shaper = Shaper::new();
        for frame in 0..6 {
            let scene = grid(frame * 100..(frame + 1) * 100, 120., 10, 130);
            assert_drawn_like_new(&mut used, 1300, &scene, &mut shaper);
        }
        let first = grid(0..100, 120., 10, 130);
        assert_drawn_like_new(&mut used, 1300, &first, &mut shaper);
    }

    #[test]
    fn a_frame_with_more_glyphs_than_the_atlas_holds_draws_all_of_them() {
        let (side, columns, cell) = (2600, 20, 130);
        let Some(mut used) = renderer(side) else {
            return;
        };
        let mut shaper = Shaper::new();
        // Fill part of the atlas first, so that the big frame overflows it halfway.
        used.render_to_image(&grid(1000..1100, 120., columns, cell), &mut shaper);
        let image = used.render_to_image(&grid(0..400, 120., columns, cell), &mut shaper);
        // Each row of the grid fits the atlas by itself.
        let row_bytes = (side * cell * 4) as usize;
        for row in 0..400 / columns {
            // With the rows above and below, whose glyphs reach into this strip.
            let first = row.saturating_sub(1);
            let last = (row + 2).min(400 / columns);
            let mut alone = grid(first * columns..last * columns, 120., columns, cell);
            for item in &mut alone.items {
                if let crate::scene::Item::Text(text) = item {
                    text.origin.1 += (first * cell) as f32;
                }
            }
            let expected = renderer(side).unwrap().render_to_image(&alone, &mut shaper);
            let strip = row as usize * row_bytes..(row as usize + 1) * row_bytes;
            assert!(image[strip.clone()] == expected[strip], "row {row} differs");
        }
    }

    #[test]
    fn a_full_atlas_is_cleared_once_then_grown_to_the_limit_then_given_up_on() {
        assert_eq!(on_full(false, 2048, 8192), OnFull::Clear);
        assert_eq!(on_full(true, 2048, 8192), OnFull::Grow(4096));
        assert_eq!(on_full(true, 4096, 6000), OnFull::Grow(6000));
        assert_eq!(on_full(true, 8192, 8192), OnFull::Skip);
        // An atlas already at the limit is still emptied of earlier frames' glyphs.
        assert_eq!(on_full(false, 8192, 8192), OnFull::Clear);
    }

    #[test]
    fn a_bitmap_that_does_not_fit_takes_no_room() {
        let mut shelves = Shelves::new(100);
        assert_eq!(shelves.allocate(60, 60), Some((0, 0)));
        assert_eq!(shelves.allocate(60, 60), None, "no room for a second row");
        assert_eq!(shelves.allocate(200, 1), None, "wider than the atlas");
        assert_eq!(shelves.allocate(1, 200), None, "taller than the atlas");
        assert_eq!(
            shelves.allocate(30, 30),
            Some((61, 0)),
            "the first row is as it was"
        );
    }

    #[test]
    fn a_glyph_larger_than_the_atlas_grows_it_once() {
        let Some(mut used) = renderer(3200) else {
            return;
        };
        let mut shaper = Shaper::new();
        let scene = grid(0..1, 2500., 1, 0);
        assert_drawn_like_new(&mut used, 3200, &scene, &mut shaper);
        let after_first = used.glyph_atlas();
        assert!(after_first.0 > ATLAS_SIZE);
        assert_drawn_like_new(&mut used, 3200, &scene, &mut shaper);
        assert_eq!(used.glyph_atlas(), after_first, "nothing was cleared again");
    }

    #[test]
    fn a_glyph_no_atlas_can_hold_is_left_out_without_clearing() {
        let Some(mut used) = renderer(200) else {
            return;
        };
        let mut shaper = Shaper::new();
        let mut scene = grid(0..1, 100., 1, 0);
        let alone = used.render_to_image(&scene, &mut shaper);
        scene.push_text(Text::new((300., 0.), "한", 12000., Color::hex(0)));
        for _ in 0..2 {
            assert!(used.render_to_image(&scene, &mut shaper) == alone);
        }
        assert_eq!(used.glyph_atlas(), (ATLAS_SIZE, 0));
    }

    #[test]
    fn spaces_and_emoji_do_not_look_like_a_full_atlas() {
        let Some(mut used) = renderer(400) else {
            return;
        };
        let mut shaper = Shaper::new();
        let mut scene = Scene::default();
        scene.push_text(Text::new((0., 0.), "가 😀 나", 40., Color::hex(0)));
        for _ in 0..2 {
            assert_drawn_like_new(&mut used, 400, &scene, &mut shaper);
        }
        assert_eq!(used.glyph_atlas(), (ATLAS_SIZE, 0));
    }

    #[test]
    fn a_reused_atlas_has_nothing_of_the_old_glyphs_left_between_the_new_ones() {
        let Some(mut used) = renderer(1300) else {
            return;
        };
        let mut shaper = Shaper::new();
        used.render_to_image(&grid(0..100, 120., 10, 130), &mut shaper);
        used.exhaust_glyph_atlas();
        // Scaled text samples right at glyph edges, where leftovers would show.
        let mut scene = grid(200..300, 30., 10, 40);
        for item in &mut scene.items {
            if let crate::scene::Item::Text(text) = item {
                text.transform = Transform::scaling(1.5, (0., 0.));
            }
        }
        assert_drawn_like_new(&mut used, 1300, &scene, &mut shaper);
        assert_eq!(used.glyph_atlas().1, 1, "the atlas was reused");
    }
}
