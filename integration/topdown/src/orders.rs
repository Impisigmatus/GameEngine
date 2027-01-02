use std::time::Duration;

use game_engine::{RouteOptions, RouteSearch, RouteStatus, Vec2, move_top_down};

use crate::{
    chunks::{ChunkCoord, ChunkView, MapLayout},
    level::{HALF_SIZE, Level, SPEED, TILE},
    network::protocol::{MoveOrder, MoveResult, MoveStatus, MoveTarget},
};

pub(crate) const BUDGET: usize = 64;
const GRID_REVISION: u64 = 1; // The topdown level is immutable for a session.

#[derive(Default)]
pub(crate) struct Orders {
    sequence: u64,
    pub(crate) pending: Option<MoveOrder>,
    pub(crate) result: Option<MoveResult>,
    search: Option<RouteSearch>,
    path: Vec<usize>,
    waypoint: usize,
    wait_ticks: u32,
    retries: u32,
}

impl Orders {
    pub(crate) fn issue(&mut self, target: Option<MoveTarget>, online: bool) {
        self.sequence = self.sequence.saturating_add(1);
        let status = if target.is_some() {
            MoveStatus::Planning
        } else {
            MoveStatus::Cancelled
        };
        self.pending = online.then_some(MoveOrder {
            sequence: self.sequence,
            target,
        });
        self.result = Some(MoveResult {
            sequence: self.sequence,
            target,
            status: status.into(),
        });
        self.search = None;
        self.path.clear();
        self.waypoint = 0;
        self.wait_ticks = 0;
        self.retries = 0;
    }

    pub(crate) fn active(&self) -> bool {
        matches!(
            self.status(),
            Some(MoveStatus::Planning | MoveStatus::Moving | MoveStatus::Waiting)
        )
    }

    fn status(&self) -> Option<MoveStatus> {
        self.result
            .as_ref()
            .and_then(|result| MoveStatus::try_from(result.status).ok())
    }

    pub(crate) fn acknowledge(&mut self, result: MoveResult) {
        if result.sequence >= self.sequence {
            self.sequence = result.sequence;
            self.pending = None;
            self.result = Some(result);
        }
    }

    pub(crate) fn plan(&mut self, level: &Level, position: Vec2) {
        if self.status() != Some(MoveStatus::Planning) {
            return;
        }
        let target = self
            .result
            .as_ref()
            .and_then(|result| result.target)
            .expect("planning requires target");
        let Some((x, y)) = level.layout.cell_at(position) else {
            self.set_status(MoveStatus::Rejected);
            return;
        };
        let search = self.search.get_or_insert_with(|| {
            let origin = level.navigation.cell(x as usize, y as usize).unwrap();
            let goal = level
                .navigation
                .cell(target.column as usize, target.row as usize)
                .unwrap();
            RouteSearch::new(
                &level.navigation,
                origin,
                goal,
                RouteOptions {
                    revision: GRID_REVISION,
                    half_extent: HALF_SIZE / TILE,
                    blocked: None,
                },
            )
        });
        let mut budget = BUDGET;
        match search.advance(&level.navigation, GRID_REVISION, &mut budget) {
            RouteStatus::InProgress => {}
            RouteStatus::Found(path) => {
                self.path = path;
                self.waypoint = 0;
                self.search = None;
                self.set_status(MoveStatus::Moving);
            }
            RouteStatus::Unreachable | RouteStatus::Stale => {
                self.set_status(MoveStatus::Rejected);
                self.search = None;
            }
        }
    }

    fn waypoint(&self, level: &Level) -> Option<Vec2> {
        let &cell = self.path.get(self.waypoint)?;
        let (x, y) = level.navigation.coordinates(cell)?;
        Some(level.layout.cell_center(x as u32, y as u32))
    }

    pub(crate) fn next_chunk(&self, level: &Level) -> Option<ChunkCoord> {
        self.waypoint(level).map(|p| level.layout.chunk_at(p))
    }

    pub(crate) fn step(
        &mut self,
        level: &Level,
        chunks: &ChunkView,
        position: Vec2,
        delta: Duration,
    ) -> Vec2 {
        self.reach_waypoint(level, position);
        let Some(target) = self.waypoint(level) else {
            return position;
        };
        let offset = target - position;
        let distance = offset.length();
        let maximum = SPEED * delta.as_secs_f32();
        if maximum == 0.0 {
            return position;
        }
        let Some(walls) = chunks
            .collision(position)
            .filter(|_| chunks.is_active(target))
        else {
            self.wait();
            return position;
        };
        let next = move_top_down(
            position,
            Vec2::splat(HALF_SIZE),
            offset / distance.max(maximum),
            SPEED,
            delta,
            chunks.layout.bounds(),
            &walls,
        );
        if next.distance(target) >= distance - 1e-6 {
            self.wait();
            return position;
        }
        self.wait_ticks = 0;
        self.set_status(MoveStatus::Moving);
        self.reach_waypoint(level, next);
        next
    }

    fn reach_waypoint(&mut self, level: &Level, position: Vec2) {
        if self
            .waypoint(level)
            .is_some_and(|target| target.distance(position) <= 1e-5)
        {
            self.waypoint += 1;
            self.wait_ticks = 0;
            if self.waypoint == self.path.len() {
                self.set_status(MoveStatus::Arrived);
            }
        }
    }

    fn set_status(&mut self, status: MoveStatus) {
        if let Some(result) = &mut self.result {
            result.status = status.into();
        }
    }

    fn wait(&mut self) {
        self.wait_ticks += 1;
        self.set_status(MoveStatus::Waiting);
        if self.wait_ticks >= 20 {
            self.retries += 1;
            self.wait_ticks = 0;
            self.path.clear();
            self.set_status(if self.retries > 3 {
                MoveStatus::Rejected
            } else {
                MoveStatus::Planning
            });
        }
    }
}

pub(crate) fn valid(result: &MoveResult, layout: MapLayout) -> bool {
    if result.sequence == 0 {
        return false;
    }
    match MoveStatus::try_from(result.status) {
        Ok(MoveStatus::Cancelled | MoveStatus::Rejected) if result.target.is_none() => true,
        Ok(
            MoveStatus::Planning
            | MoveStatus::Moving
            | MoveStatus::Waiting
            | MoveStatus::Arrived
            | MoveStatus::Rejected,
        ) => result
            .target
            .is_some_and(|target| target.column < layout.width && target.row < layout.height),
        _ => false,
    }
}

pub(crate) fn label(result: &MoveResult) -> &'static str {
    match MoveStatus::try_from(result.status) {
        Ok(MoveStatus::Planning) => "PLANNING",
        Ok(MoveStatus::Moving) => "MOVING",
        Ok(MoveStatus::Waiting) => "WAITING",
        Ok(MoveStatus::Arrived) => "ARRIVED",
        Ok(MoveStatus::Rejected) => "NO ROUTE",
        Ok(MoveStatus::Cancelled) => "CANCELLED",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn local_order_replaces_waits_and_stops_at_target() {
        let level = Level::parse(crate::level::LOCAL_MAP).unwrap();
        let mut chunks = ChunkView::new(level.layout);
        let mut position = level.spawns[0];
        let mut orders = Orders::default();
        orders.issue(Some(MoveTarget { column: 0, row: 0 }), false);
        orders.plan(&level, position);
        assert_eq!(orders.status(), Some(MoveStatus::Rejected));

        let target = MoveTarget { column: 11, row: 6 };
        orders.issue(Some(target), false);
        orders.plan(&level, position);
        let delta = Duration::from_millis(50);
        position = orders.step(&level, &chunks, position, delta);
        position = orders.step(&level, &chunks, position, delta);
        assert_eq!(orders.status(), Some(MoveStatus::Waiting));
        chunks.request(level.area(level.layout.chunk_at(position), &BTreeSet::new()));
        while chunks.advance() {}
        let mut previous = position;
        for _ in 0..30 {
            position = orders.step(&level, &chunks, position, delta);
            assert_ne!(
                previous, position,
                "a completed waypoint must not consume the next tick"
            );
            if orders.status() == Some(MoveStatus::Arrived) {
                break;
            }
            previous = position;
        }
        assert_eq!(orders.status(), Some(MoveStatus::Arrived));
        assert!(position.abs_diff_eq(level.layout.cell_center(target.column, target.row), 1e-5));
        orders.issue(None, false);
        assert_eq!(orders.status(), Some(MoveStatus::Cancelled));
    }
}
