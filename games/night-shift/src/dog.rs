use std::time::Duration;

use game_engine::{PerceptionState, Vec2};

use crate::{
    cat::angle_delta,
    quadruped_rig::{Motion, Pose, RoutePreview},
};

pub struct DogMotion {
    heading: f32,
    standing: f32,
    gait: f32,
    pub rig: Motion,
}

impl Default for DogMotion {
    fn default() -> Self {
        Self {
            heading: 0.0,
            standing: 1.0,
            gait: 0.0,
            rig: Motion::dog(0.0),
        }
    }
}

impl DogMotion {
    pub fn turn_toward(&self, direction: Vec2, delta: Duration) -> Vec2 {
        let target = direction.y.atan2(direction.x);
        let turn = angle_delta(self.heading, target);
        let limit = 8.0 * delta.as_secs_f32();
        Vec2::from_angle(self.heading + turn.clamp(-limit, limit))
    }

    pub fn advance(
        &mut self,
        displacement: Vec2,
        facing: Vec2,
        perception: PerceptionState,
        stunned: bool,
        delta: Duration,
        route: RoutePreview<'_>,
    ) {
        let seconds = delta.as_secs_f32();
        if facing != Vec2::ZERO && !stunned {
            self.heading = facing.y.atan2(facing.x);
        }
        let target = if stunned { 0.0 } else { 1.0 };
        let posture_step = seconds / 0.28;
        self.standing += (target - self.standing).clamp(-posture_step, posture_step);
        let speed = displacement.length() / seconds.max(f32::EPSILON);
        let target = match perception {
            PerceptionState::Detected if !stunned => {
                ((speed - 1.65) / (6.2 - 1.65)).clamp(0.0, 1.0)
            }
            PerceptionState::Suspicious | PerceptionState::Lost if !stunned => -0.5,
            _ => 0.0,
        };
        let gait_step = seconds / 0.20;
        self.gait += (target - self.gait).clamp(-gait_step, gait_step);
        self.rig.advance_on_route(
            Pose {
                heading: self.heading,
                standing: self.standing,
                gait: self.gait,
            },
            displacement,
            seconds,
            route,
        );
    }
}
