use game_engine::{ParticleBurst2d, ParticleSystem2d};
mod combat;
pub(crate) mod network;
mod prediction;

use std::{
    collections::HashMap,
    sync::OnceLock,
    time::{Duration, Instant},
};

use game_engine::{
    Aabb2, AnimationClip, AnimationPlayback, Animator, AssetId, Entity, SnapshotBuffer, Sprite,
    SpriteFrame, Transform, Vec2, World,
};

use self::prediction::Prediction;

use crate::multiplayer::network::{
    SceneGeometry, decode_bounds,
    protocol::{InputCommand, PlayerMotion, WorldSnapshot},
};

const SERVER_TICK: Duration = Duration::from_millis(50);

struct Player {
    entity: Entity,
    first_tick: u64,
    motion: PlayerMotion,
    authoritative_motion: PlayerMotion,
    character: u32,
    respawn_epoch: u64,
}

#[derive(Default)]
struct PlaybackFrame {
    tick: u64,
    players: HashMap<u64, (Vec2, u64, f32)>,
    platforms: HashMap<u32, Aabb2>,
}

#[derive(Default)]
pub(crate) struct Multiplayer {
    pub(crate) particles: ParticleSystem2d,
    pub(crate) own_id: Option<u64>,
    pub(crate) transition: u64,
    jump_sequence: u64,
    attack_sequence: u64,
    attack_epoch: u64,
    input_sequence: u64,
    input_elapsed: Duration,
    pending_jump: bool,
    pending_attack: bool,
    prediction: Prediction,
    pub(crate) geometry: Option<SceneGeometry>,
    players: HashMap<u64, Player>,
    playback: Option<SnapshotBuffer<PlaybackFrame>>,
    pub(crate) zone_status: Option<bool>,
    last_tick: Option<u64>,
}

#[derive(Default)]
pub(crate) struct SampledInput {
    pub horizontal: i32,
    pub jump: bool,
    pub crouch: bool,
    pub vertical: i32,
    pub attack: bool,
}

impl Multiplayer {
    pub(crate) fn sample_input(
        &mut self,
        input: SampledInput,
        elapsed: Duration,
        force_neutral: bool,
    ) -> Option<InputCommand> {
        let scene = self.geometry.as_ref()?;
        self.pending_jump = !force_neutral && (self.pending_jump || input.jump);
        self.pending_attack = !force_neutral && (self.pending_attack || input.attack);
        self.input_elapsed += elapsed;
        if !force_neutral && self.input_elapsed < SERVER_TICK {
            return None;
        }
        self.input_elapsed = self.input_elapsed.saturating_sub(SERVER_TICK);
        if self.pending_jump {
            self.jump_sequence += 1;
            self.pending_jump = false;
        }
        if std::mem::take(&mut self.pending_attack) {
            self.attack_sequence += 1;
            self.attack_epoch = self.own_respawn_epoch().unwrap_or_default();
        }
        self.input_sequence += 1;
        let command = InputCommand {
            horizontal: input.horizontal,
            transition: self.transition,
            jump_sequence: self.jump_sequence,
            crouch: input.crouch,
            sequence: self.input_sequence,
            attack_sequence: self.attack_sequence,
            attack_epoch: self.attack_epoch,
            vertical: input.vertical,
        };
        self.prediction.push(command, scene);
        Some(command)
    }

    pub(crate) fn practice_target(&self) -> Option<(Aabb2, u32)> {
        let target = self.geometry.as_ref()?.practice_target?;
        let (offset, health) = self.prediction.practice_target()?;
        let delta = Vec2::new(offset, 0.0);
        Some((
            Aabb2::new(target.min() + delta, target.max() + delta)?,
            health,
        ))
    }

    pub(crate) fn own_entity(&self) -> Option<Entity> {
        self.players.get(&self.own_id?).map(|player| player.entity)
    }

    pub(crate) fn own_respawn_epoch(&self) -> Option<u64> {
        self.players
            .get(&self.own_id?)
            .map(|player| player.respawn_epoch)
    }

    pub(crate) fn player_count(&self) -> usize {
        self.players.len()
    }

    pub(crate) fn apply(
        &mut self,
        snapshot: WorldSnapshot,
        received_at: Instant,
        world: &mut World,
        texture: AssetId,
    ) {
        if snapshot.transition < self.transition
            || (snapshot.transition == self.transition
                && self.last_tick.is_some_and(|tick| snapshot.tick <= tick))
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
        {
            eprintln!("Rejected invalid network actors or events");
            return;
        }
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
            self.attack_sequence = 0;
            self.attack_epoch = 0;
            self.input_sequence = 0;
            self.input_elapsed = SERVER_TICK;
            self.pending_jump = false;
            self.pending_attack = false;
            println!(
                "Network scene {} (transition {})",
                geometry.id, self.transition
            );
            self.geometry = Some(geometry);
        }
        if let Some(state) = snapshot.prediction
            && [state.x, state.y, state.vx, state.vy]
                .into_iter()
                .all(f64::is_finite)
            && (-0.25..=0.25).contains(&state.target_offset)
            && state.target_health <= 3
        {
            self.zone_status = Some(state.in_zone);
            self.attack_sequence = self.attack_sequence.max(state.acknowledged_attack);
            self.input_sequence = self.input_sequence.max(state.acknowledged_input);
            self.jump_sequence = self.jump_sequence.max(state.acknowledged_jump);
            self.prediction
                .reconcile(state, self.geometry.as_ref().expect("validated scene"));
        }
        let mut playback = PlaybackFrame {
            tick: snapshot.tick,
            platforms: platform_bounds,
            ..Default::default()
        };
        self.last_tick = Some(snapshot.tick);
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
                    .insert(entity, Animator::new(clip(motion, state.character)))
                    .expect("new entity is alive");
                Player {
                    entity,
                    first_tick: snapshot.tick,
                    motion,
                    authoritative_motion: motion,
                    character: state.character,
                    respawn_epoch: state.respawn_epoch,
                }
            });
            let respawned = player.respawn_epoch != state.respawn_epoch;
            player.respawn_epoch = state.respawn_epoch;
            if !respawned && let Some(burst) = movement_burst(player.authoritative_motion, motion) {
                self.particles
                    .emit(target - Vec2::Y * (size.y * 0.5), burst);
            }
            player.authoritative_motion = motion;
            let uses_prediction =
                self.own_id == Some(state.id) && self.prediction.position().is_some();
            if respawned || !uses_prediction {
                let sprite = world
                    .get_mut::<Sprite>(player.entity)
                    .expect("player has a sprite");
                let height_change = (size.y - sprite.size.y) * 0.5;
                sprite.size = size;
                let transform = world
                    .get_mut::<Transform>(player.entity)
                    .expect("player has a transform");
                if respawned {
                    transform.position = target.extend(0.0);
                } else {
                    // Align the newly sized sprite with the feet rendered in
                    // this frame, even when playback has no bracket yet.
                    transform.position.y += height_change;
                }
            }
            playback
                .players
                .insert(state.id, (target, state.respawn_epoch, size.y * 0.5));
            if respawned && self.own_id == Some(state.id) {
                self.pending_jump = false;
                self.pending_attack = false;
            }
            if !uses_prediction {
                set_motion(player, world, motion, state.character);
            }
        }
        self.playback
            .get_or_insert_with(|| SnapshotBuffer::new(SERVER_TICK, SERVER_TICK * 2, 8))
            .push(snapshot.transition, snapshot.tick, received_at, playback);
    }

    pub(crate) fn advance_animations(&self, elapsed: Duration, world: &mut World) {
        for player in self.players.values() {
            world
                .get_mut::<Animator>(player.entity)
                .expect("player has an animation")
                .advance(elapsed);
        }
    }

    pub(crate) fn last_correction(&self) -> Option<(f32, bool)> {
        self.prediction.last_correction
    }

    pub(crate) fn platform_bounds(&self, now: Instant) -> impl Iterator<Item = Aabb2> + '_ {
        self.playback
            .as_ref()
            .and_then(|buffer| buffer.sample(now))
            .into_iter()
            .flat_map(|sample| {
                sample.next.platforms.iter().map(move |(id, next)| {
                    let previous = sample.previous.platforms.get(id).unwrap_or(next);
                    Aabb2::new(
                        previous.min().lerp(next.min(), sample.blend),
                        previous.max().lerp(next.max(), sample.blend),
                    )
                    .unwrap_or(*next)
                })
            })
    }

    pub(crate) fn interpolate(&mut self, now: Instant, elapsed: Duration, world: &mut World) {
        let sample = self.playback.as_ref().and_then(|buffer| buffer.sample(now));
        self.prediction.smooth(elapsed.as_secs_f32());
        self.particles.update(elapsed);
        for (&id, player) in &mut self.players {
            let position = if Some(id) == self.own_id
                && let (Some(position), Some((crouched, motion)), Some(geometry)) = (
                    self.prediction.position(),
                    self.prediction.pose(),
                    self.geometry.as_ref(),
                ) {
                let half_height = if crouched {
                    geometry.crouched_half_height
                } else {
                    geometry.player_half_extent
                };
                world
                    .get_mut::<Sprite>(player.entity)
                    .expect("player has a sprite")
                    .size
                    .y = half_height * 2.0;
                set_motion(player, world, motion, player.character);
                position
            } else {
                sample
                    .as_ref()
                    .and_then(|sample| {
                        let &(next, epoch, next_half) = sample.next.players.get(&id)?;
                        if sample.next.tick < player.first_tick || epoch != player.respawn_epoch {
                            return None;
                        }
                        let (previous, previous_half) = match sample.previous.players.get(&id) {
                            Some(&(position, previous_epoch, half))
                                if sample.previous.tick >= player.first_tick
                                    && previous_epoch == epoch =>
                            {
                                (position, half)
                            }
                            _ => (next, next_half),
                        };
                        let half = world
                            .get::<Sprite>(player.entity)
                            .expect("player has a sprite")
                            .size
                            .y
                            * 0.5;
                        Some(
                            (previous - Vec2::Y * previous_half)
                                .lerp(next - Vec2::Y * next_half, sample.blend)
                                + Vec2::Y * half,
                        )
                    })
                    .unwrap_or_else(|| {
                        world
                            .get::<Transform>(player.entity)
                            .expect("player has a transform")
                            .position
                            .truncate()
                    })
            };
            world
                .get_mut::<Transform>(player.entity)
                .expect("player has a transform")
                .position = position.extend(0.0);
        }
    }

    pub(crate) fn clear(&mut self, world: &mut World) {
        for (_, player) in self.players.drain() {
            world.despawn(player.entity);
        }
        self.particles.clear();
        *self = Self {
            particles: std::mem::take(&mut self.particles),
            own_id: self.own_id,
            ..Self::default()
        };
    }
}

fn movement_burst(previous: PlayerMotion, current: PlayerMotion) -> Option<ParticleBurst2d> {
    let grounded = |motion| matches!(motion, PlayerMotion::Idle | PlayerMotion::Walk);
    let takeoff = grounded(previous) && current == PlayerMotion::Jump;
    let landing = matches!(previous, PlayerMotion::Jump | PlayerMotion::Fall) && grounded(current);
    if !takeoff && !landing {
        return None;
    }
    Some(ParticleBurst2d {
        count: if takeoff { 9 } else { 15 },
        lifetime: Duration::from_millis(if takeoff { 270 } else { 360 }),
        velocity: Vec2::new(0.0, 0.16),
        spread: Vec2::new(if takeoff { 0.38 } else { 0.57 }, 0.11),
        acceleration: Vec2::new(0.0, -0.22),
        size: [0.026, if takeoff { 0.012 } else { 0.047 }],
        start_color: if takeoff {
            [0.42, 0.81, 1.0, 0.94]
        } else {
            [1.0, 0.83, 0.46, 0.9]
        },
        end_color: [0.52, 0.62, 0.72, 0.0],
    })
}

fn set_motion(player: &mut Player, world: &mut World, motion: PlayerMotion, character: u32) {
    if player.motion != motion || player.character != character {
        player.motion = motion;
        player.character = character;
        *world
            .get_mut::<Animator>(player.entity)
            .expect("player has an animation") = Animator::new(clip(motion, character));
    }
}

fn clip(motion: PlayerMotion, character: u32) -> AnimationClip {
    static CLIPS: OnceLock<[AnimationClip; 8]> = OnceLock::new();
    let clips = CLIPS.get_or_init(|| {
        let settings = [
            (AnimationPlayback::Loop, [450, 450]),
            (AnimationPlayback::Loop, [100, 100]),
            (AnimationPlayback::Once, [90, 160]),
            (AnimationPlayback::Once, [100, 180]),
        ];
        // Tight bounds within each 32×32 cell of player-animation.png.
        let frame_bounds = [
            [(4, 4, 24, 26), (4, 5, 24, 26)],
            [(3, 4, 25, 26), (4, 5, 25, 26)],
            [(4, 4, 24, 27), (4, 3, 24, 27)],
            [(3, 4, 26, 26), (3, 3, 26, 26)],
        ];
        std::array::from_fn(|index| {
            let row = index % 4;
            let (playback, durations) = settings[row];
            AnimationClip::new(
                playback,
                durations.into_iter().enumerate().map(|(column, millis)| {
                    let (x, y, width, height) = frame_bounds[row][column];
                    (
                        SpriteFrame {
                            x: 32 * column as u32 + x,
                            y: 32 * index as u32 + y,
                            width,
                            height,
                        },
                        Duration::from_millis(millis),
                    )
                }),
            )
            .expect("built-in clips have valid frame durations")
        })
    });
    clips[usize::from(character == 1) * 4
        + match motion {
            PlayerMotion::Unspecified | PlayerMotion::Idle => 0,
            PlayerMotion::Walk => 1,
            PlayerMotion::Jump => 2,
            PlayerMotion::Fall => 3,
        }]
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_keep_the_active_frame_and_transitions_restart_animation() {
        use crate::multiplayer::network::protocol::{PlayerState, Scene, StaticCollider2d};
        use game_engine::AssetStore;

        let mut store =
            AssetStore::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"));
        let texture = store.load("textures/player-animation.png").unwrap();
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
                tilemap: Some(crate::multiplayer::network::test_tilemap()),
                crouched_half_height: 0.075,
                ..Default::default()
            }),
            players: vec![PlayerState {
                id: 1,
                x: 0.0,
                y: 0.0,
                motion: motion.into(),
                crouched: false,
                character: 0,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut multiplayer = Multiplayer::default();
        let mut world = World::new();
        multiplayer.apply(snapshot(1, 0, PlayerMotion::Walk), now, &mut world, texture);
        let player = multiplayer.players[&1].entity;
        multiplayer.advance_animations(Duration::from_millis(100), &mut world);
        assert_eq!(world.get::<Animator>(player).unwrap().frame().x, 36);

        multiplayer.apply(snapshot(2, 0, PlayerMotion::Walk), now, &mut world, texture);
        assert_eq!(world.get::<Animator>(player).unwrap().frame().x, 36);
        multiplayer.apply(snapshot(3, 0, PlayerMotion::Jump), now, &mut world, texture);
        assert_eq!(world.get::<Animator>(player).unwrap().frame().y, 68);

        assert!(!multiplayer.particles.is_empty());
        multiplayer.particles.update(Duration::from_secs(1));
        multiplayer.apply(snapshot(3, 0, PlayerMotion::Idle), now, &mut world, texture);
        multiplayer.apply(snapshot(4, 0, PlayerMotion::Jump), now, &mut world, texture);
        assert!(multiplayer.particles.is_empty());

        multiplayer.apply(snapshot(5, 0, PlayerMotion::Fall), now, &mut world, texture);
        assert!(multiplayer.particles.is_empty());
        multiplayer.apply(snapshot(6, 0, PlayerMotion::Idle), now, &mut world, texture);
        assert!(!multiplayer.particles.is_empty());

        multiplayer.apply(snapshot(7, 1, PlayerMotion::Fall), now, &mut world, texture);
        assert!(multiplayer.particles.is_empty());
        assert!(!world.contains(player));
        let player = multiplayer.players[&1].entity;
        let frame = world.get::<Animator>(player).unwrap().frame();
        assert_eq!((frame.x, frame.y), (3, 100));
        let mut outside_interest = snapshot(8, 1, PlayerMotion::Fall);
        outside_interest.players.clear();
        multiplayer.apply(outside_interest, now, &mut world, texture);
        assert!(world.get::<Animator>(player).is_none());
        multiplayer.apply(snapshot(9, 1, PlayerMotion::Idle), now, &mut world, texture);
        assert!(multiplayer.particles.is_empty());
        let player = multiplayer.players[&1].entity;
        let feet = |world: &World| {
            world.get::<Transform>(player).unwrap().position.y
                - world.get::<Sprite>(player).unwrap().size.y * 0.5
        };
        let original_feet = feet(&world);
        let mut crouch = snapshot(10, 1, PlayerMotion::Idle);
        crouch.players[0].crouched = true;
        crouch.players[0].y = -0.065;
        multiplayer.apply(crouch, now + SERVER_TICK, &mut world, texture);
        assert!((feet(&world) - original_feet).abs() < 1e-6);
        multiplayer.interpolate(now + SERVER_TICK, Duration::ZERO, &mut world);
        assert!((feet(&world) - original_feet).abs() < 1e-6);

        let mut respawn = snapshot(11, 1, PlayerMotion::Idle);
        respawn.players[0].y = 0.5;
        respawn.players[0].respawn_epoch = 1;
        multiplayer.apply(respawn, now + SERVER_TICK * 2, &mut world, texture);
        assert_eq!(world.get::<Transform>(player).unwrap().position.y, 0.5);
        multiplayer.interpolate(now + SERVER_TICK * 2, Duration::ZERO, &mut world);
        assert_eq!(world.get::<Transform>(player).unwrap().position.y, 0.5);

        multiplayer.clear(&mut world);
        assert_eq!(multiplayer.player_count(), 0);
    }
}
