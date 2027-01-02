#[path = "../../../integration/support/embedded_assets.rs"]
mod embedded_assets;

use std::{path::Path, sync::mpsc, time::Duration};

use image::{Rgba, RgbaImage};

use crate::{
    AmbientLight2d, AssetId, AssetStore, MultiLighting2d, NormalMap2d, OrthographicCamera,
    ParallaxLayer2d, PhysicalSize, PointLight2d, Quat, Sprite, SpriteMaterial2d, Transform, Vec2,
    Vec3, World,
};

use super::{
    post::PostProcessor,
    sprite::{Overlay, SpriteRenderer},
    target::{SCENE_FORMAT, Target2d, TargetStore},
};

const SIZE: PhysicalSize<u32> = PhysicalSize::new(32, 24);
const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Difference {
    maximum: u8,
    mismatched: u32,
    first: Option<(u32, u32)>,
}

fn compare(expected: &RgbaImage, actual: &RgbaImage, rgb_tolerance: u8) -> Difference {
    assert_eq!(expected.dimensions(), actual.dimensions());
    let mut difference = Difference::default();
    for ((x, y, expected), actual) in expected.enumerate_pixels().zip(actual.pixels()) {
        let rgb = (0..3)
            .map(|i| expected[i].abs_diff(actual[i]))
            .max()
            .unwrap();
        let alpha = expected[3].abs_diff(actual[3]);
        difference.maximum = difference.maximum.max(rgb).max(alpha);
        if rgb > rgb_tolerance || alpha != 0 {
            difference.first.get_or_insert((x, y));
            difference.mismatched += 1;
        }
    }
    difference
}

#[test]
fn image_comparator_checks_every_pixel_and_exact_alpha() {
    let a = RgbaImage::from_pixel(2, 1, Rgba([50, 50, 50, 255]));
    let mut b = a.clone();
    b.put_pixel(1, 0, Rgba([52, 50, 50, 255]));
    assert_eq!(compare(&a, &b, 2).mismatched, 0);
    assert_eq!(compare(&a, &b, 1).first, Some((1, 0)));
    b.put_pixel(0, 0, Rgba([50, 50, 50, 254]));
    assert_eq!(compare(&a, &b, 2).first, Some((0, 0)));
}

struct Harness {
    device: wgpu::Device,
    queue: wgpu::Queue,
    sprites: SpriteRenderer,
    post: PostProcessor,
    readback: wgpu::Buffer,
    output: wgpu::Texture,
}

impl Harness {
    fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let mut sprites = SpriteRenderer::new(&device, &queue);
        sprites.configure(&device, SCENE_FORMAT);
        let mut post = PostProcessor::new(&device);
        post.prepare(&device, SIZE, OUTPUT).unwrap();
        let output = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("golden output"),
            size: extent(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
            format: OUTPUT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("golden pixels"),
            size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT * SIZE.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            device,
            queue,
            sprites,
            post,
            readback,
            output,
        }
    }

    fn paint(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        canvas: &wgpu::TextureView,
        world: &World,
        camera: OrthographicCamera,
        lit: bool,
    ) {
        let projection = camera.view_projection(SIZE).unwrap();
        if lit {
            let lights = [PointLight2d {
                position: Vec2::new(0.65, 0.26),
                color: [1.0, 0.84, 0.65],
                intensity: 1.45,
                radius: 2.8,
                height: 0.46,
            }];
            let shadows = self
                .sprites
                .lighting
                .prepare(
                    &self.queue,
                    MultiLighting2d {
                        ambient: AmbientLight2d([0.24, 0.27, 0.34]),
                        points: &lights,
                        occluders: &[],
                    },
                    projection,
                    SIZE,
                )
                .unwrap();
            self.sprites.lighting.draw_mask(encoder, shadows, None);
        }
        let draws = self
            .sprites
            .prepare(
                &self.device,
                (world, None),
                projection,
                (Overlay::Text(&[]), None, lit),
                (SIZE, 1.0, SCENE_FORMAT),
            )
            .unwrap();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: canvas,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if let Some(draws) = &draws {
            draws.draw(&mut pass);
        }
    }

    fn capture(&self, world: &World, target: &Target2d, camera: OrthographicCamera) {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.paint(&mut encoder, &target.view, world, camera, false);
        self.queue.submit([encoder.finish()]);
    }

    fn frame(&mut self, world: &World, camera: OrthographicCamera, light: bool) -> RgbaImage {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.paint(&mut encoder, &self.post.scene().view, world, camera, light);
        self.post
            .encode(
                &self.device,
                &mut encoder,
                &self.output.create_view(&Default::default()),
                SIZE,
                &[],
                None,
                None,
            )
            .unwrap();
        let pitch = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            extent(),
        );
        let index = self.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        self.readback
            .map_async(wgpu::MapMode::Read, .., move |status| {
                let _ = sender.send(status);
            });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(index.expect("golden submission was rejected")),
                timeout: Some(Duration::from_secs(3)),
            })
            .unwrap();
        receiver
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap();
        let map = self.readback.get_mapped_range(..).unwrap();
        let bytes = map
            .chunks_exact(pitch as usize)
            .flat_map(|row| row[..SIZE.width as usize * 4].iter().copied())
            .collect();
        drop(map);
        self.readback.unmap();
        RgbaImage::from_raw(SIZE.width, SIZE.height, bytes).unwrap()
    }
}

fn extent() -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: SIZE.width,
        height: SIZE.height,
        depth_or_array_layers: 1,
    }
}

fn sprite(world: &mut World, texture: AssetId, size: Vec2) -> crate::Entity {
    let entity = world.spawn();
    world
        .insert(
            entity,
            Sprite {
                texture,
                size,
                layer: 0,
            },
        )
        .unwrap();
    world.insert(entity, Transform::default()).unwrap();
    entity
}

macro_rules! reference_images {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_bytes!(concat!("../../../tests/fixtures/render-2d/", $name, ".png")))),+]
    };
}
const REFERENCES: &[(&str, &[u8])] = reference_images!(
    "normal-flat",
    "normal-tilted",
    "normal-rotated",
    "normal-reflected",
    "normal-atlas",
    "parallax-first",
    "parallax-second",
    "refraction",
    "snow-before",
    "snow-after",
);

fn fixture_directory() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/render-2d")
}

#[test]
fn golden_fixtures_are_small_rgba_frames() {
    for (_, bytes) in REFERENCES {
        let image = image::load_from_memory(bytes).unwrap();
        assert_eq!((image.width(), image.height()), (SIZE.width, SIZE.height));
        assert_eq!(image.color(), image::ColorType::Rgba8);
    }
}

fn reference(name: &str, actual: &RgbaImage, tolerance: u8) {
    let directory = fixture_directory();
    let path = directory.join(format!("{name}.png"));
    if std::env::var("GAMEENGINE_UPDATE_RENDER_GOLDENS").as_deref() == Ok("1") {
        std::fs::create_dir_all(directory).unwrap();
        actual.save(path).unwrap();
        return;
    }
    let (_, bytes) = REFERENCES
        .iter()
        .find(|(fixture, _)| *fixture == name)
        .unwrap();
    let expected = image::load_from_memory(bytes).unwrap().to_rgba8();
    let diff = compare(&expected, actual, tolerance);
    assert_eq!(
        diff.mismatched,
        0,
        "{name}: maximum channel error {}, {}/{} pixels differ, first {:?}",
        diff.maximum,
        diff.mismatched,
        SIZE.width * SIZE.height,
        diff.first
    );
}

#[tokio::test]
#[ignore = "requires a headless GPU adapter"]
async fn gpu_sprite_and_effects_goldens() {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await
        .unwrap();
    let info = adapter.get_info();
    println!(
        "Golden backend: {:?}, {} ({})",
        info.backend, info.name, info.driver
    );
    let tolerance = if info.backend == wgpu::Backend::Gl {
        3
    } else {
        2
    };
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .unwrap();
    let mut gpu = Harness::new(device, queue);
    let directory = embedded_assets::EmbeddedAssets::new(&[
        (
            "white.png",
            include_bytes!("../../../tests/fixtures/parallax-effects/assets/white.png"),
        ),
        (
            "sky.png",
            include_bytes!("../../../tests/fixtures/parallax-effects/assets/sky.png"),
        ),
        (
            "normal.png",
            include_bytes!("../../../tests/fixtures/parallax-effects/assets/normal.png"),
        ),
        (
            "refraction.wgsl",
            include_bytes!("../../../tests/fixtures/parallax-effects/refraction.wgsl"),
        ),
        (
            "snow.wgsl",
            include_bytes!("../../../tests/fixtures/parallax-effects/snow.wgsl"),
        ),
    ])
    .unwrap();
    let mut assets = AssetStore::new(directory.path());
    let white = assets.load("white.png").unwrap();
    let sky = assets.load("sky.png").unwrap();
    let normal = assets.load("normal.png").unwrap();
    let refraction = assets.load("refraction.wgsl").unwrap();
    let snow = assets.load("snow.wgsl").unwrap();
    for id in [white, sky] {
        gpu.sprites
            .upload(
                &gpu.device,
                &gpu.queue,
                id,
                assets.revision(id).unwrap(),
                &assets.get(id).unwrap(),
            )
            .unwrap();
    }
    for id in [normal, sky] {
        gpu.sprites
            .load_normal_map(&gpu.device, &gpu.queue, &assets, id)
            .unwrap();
    }

    let camera = OrthographicCamera {
        position: Vec2::ZERO,
        height: 2.0,
    };
    let mut world = World::new();
    let actor = sprite(&mut world, white, Vec2::new(1.0, 2.0 / 3.0));
    let flat = gpu.frame(&world, camera, true);
    reference("normal-flat", &flat, tolerance);
    world.insert(actor, NormalMap2d(sky)).unwrap();
    assert_eq!(
        compare(&flat, &gpu.frame(&world, camera, true), tolerance).mismatched,
        0
    );

    world.insert(actor, NormalMap2d(normal)).unwrap();
    let tilted = gpu.frame(&world, camera, true);
    reference("normal-tilted", &tilted, tolerance);
    assert!(compare(&flat, &tilted, tolerance).mismatched > 32);
    world.get_mut::<Transform>(actor).unwrap().rotation =
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let rotated = gpu.frame(&world, camera, true);
    reference("normal-rotated", &rotated, tolerance);
    assert!(compare(&tilted, &rotated, tolerance).mismatched > 32);
    *world.get_mut::<Transform>(actor).unwrap() = Transform {
        scale: Vec3::new(-1.0, 1.0, 1.0),
        ..Default::default()
    };
    let reflected = gpu.frame(&world, camera, true);
    reference("normal-reflected", &reflected, tolerance);
    assert!(compare(&tilted, &reflected, tolerance).mismatched > 32);

    *world.get_mut::<Transform>(actor).unwrap() = Transform::default();
    let clip = crate::AnimationClip::new(
        crate::AnimationPlayback::Loop,
        [(
            crate::SpriteFrame {
                x: 0,
                y: 0,
                width: 8,
                height: 16,
            },
            Duration::from_secs(1),
        )],
    )
    .unwrap();
    world.insert(actor, crate::Animator::new(clip)).unwrap();
    let atlas = gpu.frame(&world, camera, true);
    reference("normal-atlas", &atlas, tolerance);
    assert!(compare(&tilted, &atlas, tolerance).mismatched > 32);

    let mut background = World::new();
    let image = sprite(&mut background, sky, Vec2::new(3.0, 2.0));
    // A subpixel offset avoids nearest-sampling ties on boundaries in the atlas.
    let layer = ParallaxLayer2d::new(Vec2::splat(1.0 / 120.0), Vec2::splat(0.5)).unwrap();
    background.get_mut::<Transform>(image).unwrap().position =
        layer.position(camera.position).extend(0.0);
    let first = gpu.frame(&background, camera, false);
    reference("parallax-first", &first, tolerance);
    let strafed = OrthographicCamera {
        position: Vec2::new(0.5, 0.0),
        ..camera
    };
    background.get_mut::<Transform>(image).unwrap().position =
        layer.position(strafed.position).extend(0.0);
    let second = gpu.frame(&background, strafed, false);
    reference("parallax-second", &second, tolerance);
    assert!(compare(&first, &second, tolerance).mismatched > 24);

    let mut targets = TargetStore::default();
    let source = targets.create(&gpu.device, SIZE).unwrap();
    let target = targets.get(source).unwrap();
    gpu.capture(&background, target, strafed);
    let mut effect = World::new();
    let image = sprite(&mut effect, white, Vec2::new(8.0 / 3.0, 2.0));
    let water = gpu
        .sprites
        .create_material(
            &gpu.device,
            &assets,
            refraction,
            [
                [0.0, 0.0, 3.0 / 8.0, 0.5],
                [0.06, 0.17, 0.3, 0.0],
                [0.0; 4],
                [0.0; 4],
            ],
        )
        .unwrap();
    gpu.sprites
        .set_material_input(&gpu.device, water, Some((source, &target.view)))
        .unwrap();
    effect.insert(image, SpriteMaterial2d(water)).unwrap();
    assert!(gpu.sprites.samples_target(&effect, source));
    let refracted = gpu.frame(&effect, camera, false);
    reference("refraction", &refracted, tolerance);
    assert!(compare(&second, &refracted, tolerance).mismatched > 24);

    let snow = gpu
        .sprites
        .create_material(&gpu.device, &assets, snow, [[0.0; 4]; 4])
        .unwrap();
    gpu.sprites
        .set_material_input(&gpu.device, snow, Some((source, &target.view)))
        .unwrap();
    effect.insert(image, SpriteMaterial2d(snow)).unwrap();
    let mut mask = World::new();
    let mark = sprite(&mut mask, white, Vec2::splat(2.0 / 3.0));
    gpu.capture(&mask, target, camera);
    let before = gpu.frame(&effect, camera, false);
    reference("snow-before", &before, tolerance);
    mask.get_mut::<Transform>(mark).unwrap().position.x = 0.5;
    gpu.capture(&mask, target, camera);
    let after = gpu.frame(&effect, camera, false);
    reference("snow-after", &after, tolerance);
    assert!(compare(&before, &after, tolerance).mismatched > 32);
    gpu.sprites.detach_material_input(&gpu.device, source);
    assert!(targets.remove(source));
    assert!(!gpu.sprites.samples_target(&effect, source));
    let cleared = gpu.frame(&effect, camera, false);
    assert!(cleared.pixels().all(|pixel| *pixel == Rgba([0, 0, 0, 255])));
}
