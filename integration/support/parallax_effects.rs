use std::error::Error;

use game_engine::{
    AssetId, AssetStore, Entity, Frame2d, Material2dId, OrthographicCamera, ParallaxLayer2d,
    PhysicalSize, RenderTarget2dId, Renderer, Sprite, SpriteMaterial2d, Transform, Vec2, World,
};

use super::embedded_assets::EmbeddedAssets;

pub const LAYERS: usize = 3;
const MASK_CAMERA: OrthographicCamera = OrthographicCamera {
    position: Vec2::ZERO,
    height: 2.0,
};

pub struct Effects {
    background: World,
    mask: World,
    empty_mask: World,
    layers: [(Entity, ParallaxLayer2d); 2],
    stamp: Entity,
    display: [Entity; LAYERS],
    materials: [Material2dId; LAYERS],
    targets: Option<(PhysicalSize<u32>, [RenderTarget2dId; 2])>,
    mark: Option<Vec2>,
    mask_dirty: bool,
}

impl Effects {
    pub fn new(renderer: &mut Renderer, world: &mut World) -> Result<Self, Box<dyn Error>> {
        let directory = EmbeddedAssets::new(&[
            (
                "white.png",
                include_bytes!("../../tests/fixtures/parallax-effects/assets/white.png"),
            ),
            (
                "sky.png",
                include_bytes!("../../tests/fixtures/parallax-effects/assets/sky.png"),
            ),
            (
                "ridge.png",
                include_bytes!("../../tests/fixtures/parallax-effects/assets/ridge.png"),
            ),
            (
                "stamp.png",
                include_bytes!("../../tests/fixtures/parallax-effects/assets/stamp.png"),
            ),
            (
                "refraction.wgsl",
                include_bytes!("../../tests/fixtures/parallax-effects/refraction.wgsl"),
            ),
            (
                "snow.wgsl",
                include_bytes!("../../tests/fixtures/parallax-effects/snow.wgsl"),
            ),
        ])?;
        let mut assets = AssetStore::new(directory.path());
        let mut texture = |name| -> Result<_, Box<dyn Error>> {
            let id = assets.load(name)?;
            renderer.load_sprite_texture(&assets, id)?;
            Ok(id)
        };
        let white = texture("white.png")?;
        let sky = texture("sky.png")?;
        let ridge = texture("ridge.png")?;
        let brush = texture("stamp.png")?;
        let refraction = assets.load("refraction.wgsl")?;
        let snow = assets.load("snow.wgsl")?;
        let materials = [
            renderer.create_material_2d(&assets, refraction, [[0.0; 4]; 4])?,
            renderer.create_material_2d(&assets, refraction, [[0.0; 4]; 4])?,
            renderer.create_material_2d(&assets, snow, [[0.0; 4]; 4])?,
        ];
        let display = [-100, -90, 100].map(|layer| spawn(world, white, layer));
        for (entity, material) in display.into_iter().zip(materials) {
            world.insert(entity, SpriteMaterial2d(material))?;
        }
        let mut background = World::new();
        let layers = [
            (
                spawn(&mut background, sky, 0),
                ParallaxLayer2d::new(Vec2::ZERO, Vec2::new(0.13, 0.07)).unwrap(),
            ),
            (
                spawn(&mut background, ridge, 1),
                ParallaxLayer2d::new(Vec2::new(0.0, -0.5), Vec2::new(0.53, 0.20)).unwrap(),
            ),
        ];
        let mut mask = World::new();
        let stamp = spawn(&mut mask, brush, 0);
        Ok(Self {
            background,
            mask,
            empty_mask: World::new(),
            layers,
            stamp,
            display,
            materials,
            targets: None,
            mark: Some(Vec2::new(0.65, 0.60)),
            mask_dirty: true,
        })
    }

    pub fn mark(&mut self, mark: Option<Vec2>) {
        if self.mark != mark {
            self.mark = mark;
            self.mask_dirty = true;
        }
    }

    pub fn prepare(
        &mut self,
        renderer: &mut Renderer,
        world: &mut World,
        camera: &OrthographicCamera,
        size: PhysicalSize<u32>,
        phase: f32,
    ) -> Result<(), Box<dyn Error>> {
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        if self.targets.is_none_or(|(previous, _)| previous != size) {
            let background = renderer.create_render_target_2d(size)?;
            let mask = match renderer.create_render_target_2d(size) {
                Ok(mask) => mask,
                Err(error) => {
                    renderer.remove_render_target_2d(background);
                    return Err(error.into());
                }
            };
            for (material, target) in self
                .materials
                .into_iter()
                .zip([background, background, mask])
            {
                renderer.set_material_input_2d(material, Some(target))?;
            }
            if let Some((_, previous)) = self.targets.replace((size, [background, mask])) {
                for target in previous {
                    renderer.remove_render_target_2d(target);
                }
            }
            self.mask_dirty = true;
        }
        let aspect = size.width as f32 / size.height as f32;
        let span = Vec2::new(camera.height * aspect, camera.height);
        for (index, (entity, layer)) in self.layers.iter().enumerate() {
            let size = if index == 0 {
                span * 1.5
            } else {
                Vec2::new(span.x * 1.5, span.y * 0.70)
            };
            place(
                &mut self.background,
                *entity,
                layer.position(camera.position),
                size,
            );
        }
        if self.mask_dirty
            && let Some(mark) = self.mark
        {
            let span = Vec2::new(2.0 * aspect, 2.0);
            let position = (mark - Vec2::splat(0.5)) * span * Vec2::new(1.0, -1.0);
            place(&mut self.mask, self.stamp, position, Vec2::splat(0.68));
        }
        place(world, self.display[0], camera.position, span);
        place(
            world,
            self.display[1],
            camera.position + Vec2::new(0.0, -span.y * 0.30),
            Vec2::new(span.x, span.y * 0.40),
        );
        place(world, self.display[2], camera.position, span);
        let screen = [
            camera.position.x,
            camera.position.y,
            span.x.recip(),
            span.y.recip(),
        ];
        renderer.set_material_parameters_2d(
            self.materials[0],
            [screen, [0.0; 4], [0.0; 4], [0.0; 4]],
        )?;
        renderer.set_material_parameters_2d(
            self.materials[1],
            [screen, [0.018, 0.30, phase, 0.0], [0.0; 4], [0.0; 4]],
        )?;
        Ok(())
    }
    pub fn inputs<'a>(
        &'a self,
        camera: &'a OrthographicCamera,
    ) -> impl Iterator<Item = (RenderTarget2dId, Frame2d<'a>)> {
        let [background, mask] = self.targets.expect("prepare before drawing").1;
        let mask_world = if self.mark.is_some() {
            &self.mask
        } else {
            &self.empty_mask
        };
        [
            Some((
                background,
                Frame2d::new(&self.background, camera, [0.04, 0.08, 0.15, 1.0]),
            )),
            self.mask_dirty.then(|| {
                (
                    mask,
                    Frame2d::new(mask_world, &MASK_CAMERA, [0.0, 0.0, 0.0, 1.0]),
                )
            }),
        ]
        .into_iter()
        .flatten()
    }

    pub fn inputs_drawn(&mut self) {
        self.mask_dirty = false;
    }
}

fn spawn(world: &mut World, texture: AssetId, layer: i32) -> Entity {
    let id = world.spawn();
    world.insert(id, Transform::default()).unwrap();
    world
        .insert(
            id,
            Sprite {
                texture,
                size: Vec2::ONE,
                layer,
            },
        )
        .unwrap();
    id
}

fn place(world: &mut World, entity: Entity, position: Vec2, size: Vec2) {
    world.get_mut::<Sprite>(entity).unwrap().size = size;
    world.get_mut::<Transform>(entity).unwrap().position = position.extend(0.0);
}
