use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use game_engine::{AssetId, Entity, Sprite, Transform, Vec2, World};

use crate::network::{SceneGeometry, protocol::WorldSnapshot};

const SERVER_TICK: Duration = Duration::from_millis(50);

struct Player {
    entity: Entity,
    from: Vec2,
    target: Vec2,
}

#[derive(Default)]
pub(crate) struct Multiplayer {
    pub(crate) own_id: Option<u64>,
    pub(crate) transition: u64,
    jump_sequence: u64,
    pub(crate) geometry: Option<SceneGeometry>,
    players: HashMap<u64, Player>,
    last_snapshot: Option<(u64, Instant)>,
    blend_time: Duration,
}

impl Multiplayer {
    pub(crate) fn command(
        &mut self,
        horizontal: i32,
        pressed: bool,
    ) -> crate::network::protocol::InputCommand {
        if pressed {
            self.jump_sequence += 1;
        }
        crate::network::protocol::InputCommand {
            horizontal,
            transition: self.transition,
            jump_sequence: self.jump_sequence,
        }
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

        for state in snapshot.players {
            let target = Vec2::new(state.x, state.y);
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
                            size: Vec2::splat(
                                self.geometry
                                    .as_ref()
                                    .map_or(0.28, |scene| scene.player_half_extent * 2.0),
                            ),
                            layer: i32::from(own),
                        },
                    )
                    .expect("new entity is alive");
                Player {
                    entity,
                    from: target,
                    target,
                }
            });
            player.from = world
                .get::<Transform>(player.entity)
                .expect("player has a transform")
                .position
                .truncate();
            player.target = target;
        }
    }

    pub(crate) fn interpolate(&self, now: Instant, world: &mut World) {
        let Some((_, started)) = self.last_snapshot else {
            return;
        };
        let blend = blend_fraction(now.saturating_duration_since(started), self.blend_time);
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
        self.last_snapshot = None;
        self.geometry = None;
    }
}

fn blend_fraction(elapsed: Duration, interval: Duration) -> f32 {
    (elapsed.as_secs_f32() / interval.as_secs_f32()).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halfway_between_snapshots_and_no_extrapolation() {
        assert_eq!(blend_fraction(Duration::from_millis(25), SERVER_TICK), 0.5);
        assert_eq!(blend_fraction(Duration::from_millis(75), SERVER_TICK), 1.0);
    }
}
