use std::{
    collections::HashMap,
    sync::OnceLock,
    time::{Duration, Instant},
};

use game_engine::{
    Aabb2, AnimationClip, AnimationPlayback, Animator, AssetId, Entity, Sprite, SpriteFrame,
    Transform, Vec2, World,
};

use crate::network::{
    SceneGeometry, decode_bounds,
    protocol::{PlayerMotion, WorldSnapshot},
};

const SERVER_TICK: Duration = Duration::from_millis(50);

struct Player {
    entity: Entity,
    from: Vec2,
    target: Vec2,
    motion: PlayerMotion,
}

struct MovingPlatform {
    from: Aabb2,
    target: Aabb2,
}

impl MovingPlatform {
    fn bounds(&self, blend: f32) -> Option<Aabb2> {
        Aabb2::new(
            self.from.min().lerp(self.target.min(), blend),
            self.from.max().lerp(self.target.max(), blend),
        )
    }
}

#[derive(Default)]
pub(crate) struct Multiplayer {
    pub(crate) own_id: Option<u64>,
    pub(crate) transition: u64,
    jump_sequence: u64,
    pub(crate) geometry: Option<SceneGeometry>,
    players: HashMap<u64, Player>,
    platforms: HashMap<u32, MovingPlatform>,
    last_zone_event: u64,
    pub(crate) zone_status: Option<bool>,
    last_snapshot: Option<(u64, Instant)>,
    blend_time: Duration,
}

impl Multiplayer {
    pub(crate) fn command(
        &mut self,
        horizontal: i32,
        pressed: bool,
        crouch: bool,
    ) -> crate::network::protocol::InputCommand {
        if pressed {
            self.jump_sequence += 1;
        }
        crate::network::protocol::InputCommand {
            horizontal,
            transition: self.transition,
            jump_sequence: self.jump_sequence,
            crouch,
        }
    }

    pub(crate) fn own_entity(&self) -> Option<Entity> {
        self.players.get(&self.own_id?).map(|player| player.entity)
    }

    pub(crate) fn player_count(&self) -> usize {
        self.players.len()
    }

    pub(crate) fn apply(
        &mut self,
        snapshot: WorldSnapshot,
        now: Instant,
        world: &mut World,
        texture: AssetId,
    ) {
        if snapshot.transition < self.transition
            || self
                .last_snapshot
                .is_some_and(|(tick, _)| snapshot.tick <= tick)
        {
            return;
        }
        let platform_bounds = (|| {
            if snapshot.platforms.len() > 16 {
                return None;
            }
            let mut bounds = HashMap::new();
            for platform in &snapshot.platforms {
                let area = decode_bounds(platform.bounds.as_ref()?).ok()?;
                if platform.id == 0 || bounds.insert(platform.id, area).is_some() {
                    return None;
                }
            }
            Some(bounds)
        })();
        let Some(platform_bounds) = platform_bounds else {
            eprintln!("Rejected invalid moving platforms");
            return;
        };
        if snapshot.players.len() > 16
            || snapshot
                .players
                .iter()
                .any(|state| state.id == 0 || !state.x.is_finite() || !state.y.is_finite())
            || snapshot.zone_events.len() > 64
        {
            eprintln!("Rejected invalid network actors or events");
            return;
        }
        let joining = self.geometry.is_none();
        if self.geometry.is_none() || snapshot.transition != self.transition {
            let Some(geometry) = snapshot
                .scene
                .as_ref()
                .and_then(|scene| SceneGeometry::from_scene(scene).ok())
            else {
                eprintln!("Rejected invalid network scene");
                return;
            };
            self.clear(world);
            self.transition = snapshot.transition;
            self.jump_sequence = 0;
            println!(
                "Network scene {} (transition {})",
                geometry.id, self.transition
            );
            self.geometry = Some(geometry);
        }
        let previous_blend = self.blend_at(now);
        self.platforms
            .retain(|id, _| platform_bounds.contains_key(id));
        for (id, target) in platform_bounds {
            let platform = self.platforms.entry(id).or_insert(MovingPlatform {
                from: target,
                target,
            });
            platform.from = platform.bounds(previous_blend).unwrap_or(target);
            platform.target = target;
        }
        for event in snapshot.zone_events {
            if event.sequence <= self.last_zone_event {
                continue;
            }
            self.last_zone_event = event.sequence;
            if self.own_id == Some(event.player_id) && event.transition == self.transition {
                self.zone_status = Some(event.entered);
            }
            if !joining {
                println!(
                    "Player {} {} zone {} (transition {})",
                    event.player_id,
                    if event.entered { "entered" } else { "left" },
                    event.zone_id,
                    event.transition
                );
            }
        }
        self.blend_time = self.last_snapshot.map_or(SERVER_TICK, |(tick, _)| {
            SERVER_TICK * (snapshot.tick.saturating_sub(tick).clamp(1, 2) as u32)
        });
        self.last_snapshot = Some((snapshot.tick, now));
        self.players.retain(|id, player| {
            let present = snapshot.players.iter().any(|state| state.id == *id);
            if !present {
                world.despawn(player.entity);
            }
            present
        });

        let geometry = self.geometry.as_ref().expect("validated scene");
        for state in snapshot.players {
            let size = Vec2::new(
                geometry.player_half_extent,
                if state.crouched {
                    geometry.crouched_half_height
                } else {
                    geometry.player_half_extent
                },
            ) * 2.0;
            let target = Vec2::new(state.x, state.y);
            let motion = match PlayerMotion::try_from(state.motion) {
                Ok(PlayerMotion::Unspecified) | Err(_) => PlayerMotion::Idle,
                Ok(motion) => motion,
            };
            let player = self.players.entry(state.id).or_insert_with(|| {
                let entity = world.spawn();
                let own = self.own_id == Some(state.id);
                world
                    .insert(
                        entity,
                        Transform {
                            position: target.extend(0.0),
                            ..Transform::default()
                        },
                    )
                    .expect("new entity is alive");
                world
                    .insert(
                        entity,
                        Sprite {
                            texture,
                            size,
                            layer: i32::from(own),
                        },
                    )
                    .expect("new entity is alive");
                world
                    .insert(entity, Animator::new(clip(motion)))
                    .expect("new entity is alive");
                Player {
                    entity,
                    from: target,
                    target,
                    motion,
                }
            });
            player.from = world
                .get::<Transform>(player.entity)
                .expect("player has a transform")
                .position
                .truncate();
            let sprite = world
                .get_mut::<Sprite>(player.entity)
                .expect("player has a sprite");
            player.from.y += (size.y - sprite.size.y) * 0.5;
            sprite.size = size;
            player.target = target;
            if player.motion != motion {
                player.motion = motion;
                *world
                    .get_mut::<Animator>(player.entity)
                    .expect("player has an animation") = Animator::new(clip(motion));
            }
        }
    }

    pub(crate) fn advance_animations(&self, elapsed: Duration, world: &mut World) {
        for player in self.players.values() {
            world
                .get_mut::<Animator>(player.entity)
                .expect("player has an animation")
                .advance(elapsed);
        }
    }

    fn blend_at(&self, now: Instant) -> f32 {
        self.last_snapshot.map_or(1.0, |(_, started)| {
            blend_fraction(now.saturating_duration_since(started), self.blend_time)
        })
    }

    pub(crate) fn platform_bounds(&self, now: Instant) -> impl Iterator<Item = Aabb2> + '_ {
        let blend = self.blend_at(now);
        self.platforms
            .values()
            .filter_map(move |platform| platform.bounds(blend))
    }

    pub(crate) fn interpolate(&self, now: Instant, world: &mut World) {
        let blend = self.blend_at(now);
        for player in self.players.values() {
            world
                .get_mut::<Transform>(player.entity)
                .expect("player has a transform")
                .position = player.from.lerp(player.target, blend).extend(0.0);
        }
    }

    pub(crate) fn clear(&mut self, world: &mut World) {
        for (_, player) in self.players.drain() {
            world.despawn(player.entity);
        }
        self.platforms.clear();
        self.zone_status = None;
        self.last_snapshot = None;
        self.geometry = None;
    }
}

fn clip(motion: PlayerMotion) -> AnimationClip {
    static CLIPS: OnceLock<[AnimationClip; 4]> = OnceLock::new();
    let clips = CLIPS.get_or_init(|| {
        let settings = [
            (AnimationPlayback::Loop, [450, 450]),
            (AnimationPlayback::Loop, [100, 100]),
            (AnimationPlayback::Once, [90, 160]),
            (AnimationPlayback::Once, [100, 180]),
        ];
        std::array::from_fn(|row| {
            let (playback, durations) = settings[row];
            AnimationClip::new(
                playback,
                durations.into_iter().enumerate().map(|(column, millis)| {
                    (
                        SpriteFrame {
                            x: 32 * column as u32,
                            y: 32 * row as u32,
                            width: 32,
                            height: 32,
                        },
                        Duration::from_millis(millis),
                    )
                }),
            )
            .expect("built-in clips have valid frame durations")
        })
    });
    clips[match motion {
        PlayerMotion::Unspecified | PlayerMotion::Idle => 0,
        PlayerMotion::Walk => 1,
        PlayerMotion::Jump => 2,
        PlayerMotion::Fall => 3,
    }]
    .clone()
}

fn blend_fraction(elapsed: Duration, interval: Duration) -> f32 {
    (elapsed.as_secs_f32() / interval.as_secs_f32()).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_keep_the_active_frame_and_transitions_restart_animation() {
        use crate::network::protocol::{PlayerState, Scene, StaticCollider2d};
        use game_engine::AssetStore;

        let mut store =
            AssetStore::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"));
        let texture = store.load("player-animation.png").unwrap();
        let now = Instant::now();
        let bounds = StaticCollider2d {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 1.0,
        };
        let snapshot = |tick, transition, motion: PlayerMotion| WorldSnapshot {
            tick,
            transition,
            scene: Some(Scene {
                id: 1,
                static_colliders: vec![bounds],
                player_half_extent: 0.14,
                exit: Some(bounds),
                tilemap: Some(crate::network::test_tilemap()),
                crouched_half_height: 0.075,
                ..Default::default()
            }),
            players: vec![PlayerState {
                id: 1,
                x: 0.0,
                y: 0.0,
                motion: motion.into(),
                crouched: false,
            }],
            ..Default::default()
        };
        let mut multiplayer = Multiplayer::default();
        let mut world = World::new();
        multiplayer.apply(snapshot(1, 0, PlayerMotion::Walk), now, &mut world, texture);
        let player = multiplayer.players[&1].entity;
        multiplayer.advance_animations(Duration::from_millis(100), &mut world);
        assert_eq!(world.get::<Animator>(player).unwrap().frame().x, 32);

        multiplayer.apply(snapshot(2, 0, PlayerMotion::Walk), now, &mut world, texture);
        assert_eq!(world.get::<Animator>(player).unwrap().frame().x, 32);
        multiplayer.apply(snapshot(3, 0, PlayerMotion::Jump), now, &mut world, texture);
        assert_eq!(world.get::<Animator>(player).unwrap().frame().y, 64);

        multiplayer.apply(snapshot(4, 1, PlayerMotion::Fall), now, &mut world, texture);
        assert!(!world.contains(player));
        let player = multiplayer.players[&1].entity;
        let frame = world.get::<Animator>(player).unwrap().frame();
        assert_eq!((frame.x, frame.y), (0, 96));
        multiplayer.clear(&mut world);
        assert!(world.get::<Animator>(player).is_none());
    }

    #[test]
    fn halfway_between_snapshots_and_no_extrapolation() {
        assert_eq!(blend_fraction(Duration::from_millis(25), SERVER_TICK), 0.5);
        assert_eq!(blend_fraction(Duration::from_millis(75), SERVER_TICK), 1.0);
    }
}
