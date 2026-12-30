use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::{Aabb2, Vec2};

/// A world-space region where a target may be hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hurtbox2d {
    pub target: u64,
    pub bounds: Aabb2,
}

/// A melee attack active for the current tick. Keep its ID while it is active.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hitbox2d {
    pub attacker: u64,
    pub attack_id: u64,
    pub bounds: Aabb2,
    pub damage: u32,
    pub knockback: Vec2,
    pub invulnerability_ticks: u64,
}

/// Combat state supplied and retained by the caller, independent of movement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Combatant2d {
    pub id: u64,
    pub hurtbox: Aabb2,
    pub health: u32,
    /// The most recent knockback impulse. Movement can consume it after a step.
    pub knockback: Vec2,
    /// The first tick on which the actor can take damage again.
    pub invulnerable_until: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitEvent2d {
    pub attacker: u64,
    pub attack_id: u64,
    pub target: u64,
    pub damage: u32,
    pub knockback: Vec2,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[non_exhaustive]
pub enum CombatError2d {
    #[error("multiple combatants have the same ID")]
    DuplicateActor,
    #[error("multiple hitboxes have the same attacker and attack ID")]
    DuplicateAttack,
    #[error("knockback must have finite coordinates")]
    InvalidKnockback,
    #[error("combat ticks must not move backward")]
    InvalidTick,
    #[error("projectile path and nonnegative radius must be finite")]
    InvalidProjectile,
}

/// Remembers which targets each active attack has already hit.
///
/// Keep this alongside combatants when checkpointing a simulation.
#[derive(Clone, Debug, Default)]
pub struct CombatState2d {
    hits: BTreeMap<(u64, u64), BTreeSet<u64>>,
    last_tick: Option<u64>,
}

impl CombatState2d {
    /// Resolve hits in attacker, attack and target ID order. An attack can hit
    /// each target once while it remains active. Removing it retires its hit
    /// history, so callers should use a new attack ID for the next attack.
    /// Invalid inputs leave both the combatants and hit history unchanged.
    pub fn step(
        &mut self,
        tick: u64,
        active: &[Hitbox2d],
        actors: &mut [Combatant2d],
    ) -> Result<Vec<HitEvent2d>, CombatError2d> {
        if self.last_tick.is_some_and(|last_tick| tick < last_tick) {
            return Err(CombatError2d::InvalidTick);
        }
        let mut actor_indices = BTreeMap::new();
        for (index, actor) in actors.iter().enumerate() {
            if actor_indices.insert(actor.id, index).is_some() {
                return Err(CombatError2d::DuplicateActor);
            }
            if !actor.knockback.is_finite() {
                return Err(CombatError2d::InvalidKnockback);
            }
        }
        let mut attacks = BTreeMap::new();
        for attack in active {
            if !attack.knockback.is_finite() {
                return Err(CombatError2d::InvalidKnockback);
            }
            if attacks
                .insert((attack.attacker, attack.attack_id), attack)
                .is_some()
            {
                return Err(CombatError2d::DuplicateAttack);
            }
        }

        self.last_tick = Some(tick);
        self.hits.retain(|key, _| attacks.contains_key(key));
        let mut events = Vec::new();
        for (key, attack) in attacks {
            if attack.damage == 0 {
                continue;
            }
            let hit_targets = self.hits.entry(key).or_default();
            for &index in actor_indices.values() {
                let actor = &mut actors[index];
                if actor.id == attack.attacker
                    || actor.health == 0
                    || tick < actor.invulnerable_until
                    || !attack.bounds.overlaps(actor.hurtbox)
                    || !hit_targets.insert(actor.id)
                {
                    continue;
                }

                let damage = attack.damage.min(actor.health);
                actor.health -= damage;
                actor.knockback = attack.knockback;
                actor.invulnerable_until = tick.saturating_add(attack.invulnerability_ticks);
                events.push(HitEvent2d {
                    attacker: attack.attacker,
                    attack_id: attack.attack_id,
                    target: actor.id,
                    damage,
                    knockback: attack.knockback,
                });
            }
        }
        Ok(events)
    }
}

/// A wall index or target ID hit by a projectile.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ProjectileContact2d {
    Wall(usize),
    Target(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectileHit2d {
    pub contact: ProjectileContact2d,
    /// Time of first contact as a fraction of the supplied displacement.
    pub fraction: f32,
    pub position: Vec2,
}

/// Sweep a circular projectile along a single tick's displacement. The start
/// counts as a hit if it already touches a collider. Walls win ties with
/// targets, then the earliest wall index or lowest target ID wins.
/// A zero radius casts a point, including contact on rectangle edges.
pub fn cast_projectile_2d(
    start: Vec2,
    delta: Vec2,
    radius: f32,
    walls: &[Aabb2],
    targets: &[Hurtbox2d],
) -> Result<Option<ProjectileHit2d>, CombatError2d> {
    if !start.is_finite() || !(start + delta).is_finite() || !radius.is_finite() || radius < 0.0 {
        return Err(CombatError2d::InvalidProjectile);
    }

    let start = start.as_dvec2();
    let delta = delta.as_dvec2();
    let radius = f64::from(radius);
    let candidates = walls
        .iter()
        .copied()
        .enumerate()
        .map(|(index, bounds)| (ProjectileContact2d::Wall(index), bounds))
        .chain(
            targets
                .iter()
                .map(|target| (ProjectileContact2d::Target(target.target), target.bounds)),
        );
    let first = candidates
        .filter_map(|(contact, bounds)| {
            sweep_circle(start, delta, radius, bounds).map(|fraction| (fraction, contact))
        })
        .min_by(
            |(first_time, first_contact), (second_time, second_contact)| {
                first_time
                    .total_cmp(second_time)
                    .then_with(|| first_contact.cmp(second_contact))
            },
        );
    Ok(first.map(|(fraction, contact)| ProjectileHit2d {
        contact,
        fraction: fraction as f32,
        position: (start + delta * fraction).as_vec2(),
    }))
}

fn sweep_circle(start: glam::DVec2, delta: glam::DVec2, radius: f64, bounds: Aabb2) -> Option<f64> {
    let min = bounds.min().as_dvec2();
    let max = bounds.max().as_dvec2();
    // The box expanded by a circle is the union of two strips and four
    // corner circles. A uniformly expanded rectangle would hit too early.
    let x = glam::DVec2::new(radius, 0.0);
    let y = glam::DVec2::new(0.0, radius);
    let corners = [
        min,
        glam::DVec2::new(min.x, max.y),
        max,
        glam::DVec2::new(max.x, min.y),
    ];
    [
        segment_rectangle(start, delta, min - x, max + x),
        segment_rectangle(start, delta, min - y, max + y),
    ]
    .into_iter()
    .flatten()
    .chain(
        corners
            .into_iter()
            .filter_map(|corner| segment_circle(start - corner, delta, radius)),
    )
    .min_by(f64::total_cmp)
}

fn segment_rectangle(
    start: glam::DVec2,
    delta: glam::DVec2,
    min: glam::DVec2,
    max: glam::DVec2,
) -> Option<f64> {
    let mut entry: f64 = 0.0;
    let mut exit: f64 = 1.0;
    for axis in 0..2 {
        if delta[axis] == 0.0 {
            if start[axis] < min[axis] || start[axis] > max[axis] {
                return None;
            }
        } else {
            let near = (min[axis] - start[axis]) / delta[axis];
            let far = (max[axis] - start[axis]) / delta[axis];
            entry = entry.max(near.min(far));
            exit = exit.min(near.max(far));
            if entry > exit {
                return None;
            }
        }
    }
    Some(entry)
}

fn segment_circle(offset: glam::DVec2, delta: glam::DVec2, radius: f64) -> Option<f64> {
    let c = offset.length_squared() - radius * radius;
    if c <= 0.0 {
        return Some(0.0);
    }
    let a = delta.length_squared();
    let b = offset.dot(delta);
    if a == 0.0 || b >= 0.0 {
        return None;
    }
    let cross = offset.perp_dot(delta);
    let discriminant = a * radius * radius - cross * cross;
    if discriminant < 0.0 {
        return None;
    }
    let entry = c / (-b + discriminant.sqrt());
    (0.0..=1.0).contains(&entry).then_some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(min: Vec2, max: Vec2) -> Aabb2 {
        Aabb2::new(min, max).unwrap()
    }

    fn actor() -> Combatant2d {
        Combatant2d {
            id: 2,
            hurtbox: bounds(Vec2::ZERO, Vec2::ONE),
            health: 20,
            knockback: Vec2::ZERO,
            invulnerable_until: 0,
        }
    }

    fn attack(attack_id: u64) -> Hitbox2d {
        Hitbox2d {
            attacker: 1,
            attack_id,
            bounds: bounds(Vec2::ZERO, Vec2::ONE),
            damage: 3,
            knockback: Vec2::X,
            invulnerability_ticks: 2,
        }
    }

    #[test]
    fn melee_resolves_stable_order_without_repeating_active_hits() {
        let mut state = CombatState2d::default();
        let mut actors = [actor()];
        let attacks = [attack(8), attack(7)];
        let hit = state.step(10, &attacks, &mut actors).unwrap();
        assert_eq!(hit[0].attack_id, 7);
        assert_eq!(hit.len(), 1);
        assert_eq!(actors[0].knockback, Vec2::X);
        assert!(state.step(11, &attacks, &mut actors).unwrap().is_empty());
        let hit = state.step(12, &attacks, &mut actors).unwrap();
        assert_eq!(hit[0].attack_id, 8);
        assert_eq!(hit.len(), 1);
        assert!(state.step(15, &attacks, &mut actors).unwrap().is_empty());
        assert_eq!(actors[0].health, 14);
    }

    #[test]
    fn melee_invalid_input_does_not_consume_the_tick_or_change_an_actor() {
        let mut state = CombatState2d::default();
        let mut actors = [actor()];
        let before = actors;
        assert_eq!(
            state.step(4, &[attack(1), attack(1)], &mut actors),
            Err(CombatError2d::DuplicateAttack)
        );
        assert_eq!(actors, before);
        assert_eq!(state.step(3, &[attack(1)], &mut actors).unwrap().len(), 1);
    }

    #[test]
    fn circular_sweep_checks_real_corners_and_thin_walls() {
        let square = bounds(Vec2::ZERO, Vec2::ONE);
        let miss = cast_projectile_2d(
            Vec2::splat(-0.2),
            Vec2::new(0.02, -0.02),
            0.25,
            &[square],
            &[],
        )
        .unwrap();
        assert_eq!(miss, None);

        let thin_wall = bounds(Vec2::new(0.5, 0.0), Vec2::new(0.51, 1.0));
        let targets = [Hurtbox2d {
            target: 7,
            bounds: thin_wall,
        }];
        let hit = cast_projectile_2d(
            Vec2::new(-2.0, 0.5),
            Vec2::new(10.0, 0.0),
            0.25,
            &[thin_wall],
            &targets,
        )
        .unwrap()
        .unwrap();
        assert_eq!(hit.contact, ProjectileContact2d::Wall(0));
        assert_eq!(hit.position, Vec2::new(0.25, 0.5));
    }
}
