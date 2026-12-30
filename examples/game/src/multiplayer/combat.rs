use game_engine::{Aabb2, CombatState2d, Combatant2d, Hitbox2d, Vec2};

use super::network::{
    SceneGeometry,
    protocol::{InputCommand, PredictionState},
};

const HEALTH: u32 = 3;

pub(super) fn step_predicted(
    state: &mut PredictionState,
    input: &InputCommand,
    scene: &SceneGeometry,
    hz: u64,
) {
    if let Some(target) = scene.practice_target {
        let sequence = if input.attack_epoch == state.respawn_epoch {
            input.attack_sequence
        } else {
            0
        };
        step_target(state, sequence, target, hz);
    }
}

fn step_target(state: &mut PredictionState, sequence: u64, bounds: Aabb2, hz: u64) {
    let tick = state.scene_tick;
    if state.target_health == 0 && tick >= state.target_invulnerable_until {
        state.target_health = HEALTH;
        state.target_offset = 0.0;
        state.target_invulnerable_until = 0;
    }
    if sequence <= state.acknowledged_attack {
        return;
    }
    state.acknowledged_attack = sequence;
    let position = Vec2::new(state.x as f32, state.y as f32);
    let extent = Vec2::new(0.48, 0.15);
    let offset = Vec2::new(state.target_offset, 0.0);
    let (Some(hitbox), Some(hurtbox)) = (
        Aabb2::new(position - extent, position + extent),
        Aabb2::new(bounds.min() + offset, bounds.max() + offset),
    ) else {
        return;
    };

    let knockback = if position.x <= state.target_offset {
        0.125
    } else {
        -0.125
    };
    let mut actors = [Combatant2d {
        id: 2,
        hurtbox,
        health: state.target_health,
        knockback: Vec2::ZERO,
        invulnerable_until: state.target_invulnerable_until,
    }];
    let attack = Hitbox2d {
        attacker: 1,
        attack_id: sequence,
        bounds: hitbox,
        damage: 1,
        knockback: Vec2::new(knockback, 0.0),
        invulnerability_ticks: 4 * (hz / 20),
    };
    if CombatState2d::default()
        .step(tick, &[attack], &mut actors)
        .is_ok()
    {
        let [target] = actors;
        state.target_health = target.health;
        state.target_invulnerable_until = target.invulnerable_until;
        state.target_offset = (state.target_offset + target.knockback.x).clamp(-0.25, 0.25);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn practice_target_matches_go_checkpoints() {
        let bounds = Aabb2::new(Vec2::new(-0.10, -0.40), Vec2::new(0.10, -0.14)).unwrap();
        let mut state = PredictionState {
            target_health: HEALTH,
            ..Default::default()
        };
        for line in include_str!("../../../proto/combat-cases.tsv")
            .lines()
            .skip(1)
        {
            let fields: Vec<_> = line.split('\t').collect();
            state.scene_tick = fields[0].parse().unwrap();
            let sequence = fields[1].parse().unwrap();
            state.x = fields[2].parse().unwrap();
            state.y = fields[3].parse().unwrap();
            step_target(&mut state, sequence, bounds, 20);
            assert_eq!(
                state.target_health,
                fields[4].parse::<u32>().unwrap(),
                "{line}"
            );
            assert_eq!(
                state.target_invulnerable_until,
                fields[5].parse::<u64>().unwrap(),
                "{line}"
            );
            assert_eq!(
                state.target_offset,
                fields[6].parse::<f32>().unwrap(),
                "{line}"
            );
            assert_eq!(
                state.acknowledged_attack,
                fields[7].parse::<u64>().unwrap(),
                "{line}"
            );
        }
    }
}
