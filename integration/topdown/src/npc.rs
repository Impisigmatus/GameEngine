use std::{collections::VecDeque, time::Duration};

use game_engine::{PathSearch, PathStatus, Vec2, move_top_down};

use crate::{
    chunks::{ChunkView, MapLayout},
    level::{HALF_SIZE, Level, TILE},
    network::protocol::Npc,
    perception::{Footsteps, SIGHT_BUDGET, Sense},
};

const SEARCH_BUDGET: usize = 32;
const WAIT_TICKS: usize = 10;
const SPEED: f32 = 0.85;

struct Patrol {
    position: Vec2,
    route: Vec<usize>,
    goal: usize,
    search: Option<PathSearch>,
    path: VecDeque<usize>,
    blocked: Option<usize>,
    blocked_ticks: usize,
    cooldown: usize,
    waiting: bool,
    resting: bool,
    sense: Sense,
}

#[derive(Default)]
pub(crate) struct Patrols {
    agents: Vec<Patrol>,
    cursor: usize,
    night: bool,
    tick: u64,
    footsteps: Footsteps,
}

impl Patrols {
    pub(crate) fn new(level: &Level) -> Self {
        Self {
            agents: level
                .patrols
                .iter()
                .map(|route| Patrol {
                    position: center(level, route[0]),
                    route: route.clone(),
                    goal: 1,
                    search: None,
                    path: VecDeque::new(),
                    blocked: None,
                    blocked_ticks: 0,
                    cooldown: 0,
                    waiting: true,
                    resting: false,
                    sense: Sense::default(),
                })
                .collect(),
            cursor: 0,
            ..Self::default()
        }
    }

    pub(crate) fn visible(&self, chunks: &ChunkView) -> Vec<Npc> {
        self.agents
            .iter()
            .enumerate()
            .filter(|(_, npc)| chunks.is_active(npc.position))
            .map(|(index, npc)| {
                npc.sense
                    .snapshot(index as u64 + 1, npc.position, npc.waiting, npc.resting)
            })
            .collect()
    }

    pub(crate) fn perceive(&mut self, chunks: &ChunkView, before: Vec2, player: Vec2) {
        self.tick += 1;
        let noise = self.footsteps.update(before, player);
        let mut budget = SIGHT_BUDGET;
        for npc in &mut self.agents {
            npc.sense
                .update(self.tick, npc.position, player, noise, chunks, &mut budget);
        }
    }

    pub(crate) fn plan(&mut self, level: &Level, chunks: &ChunkView, night: bool) {
        if self.night != night {
            self.night = night;
            for npc in &mut self.agents {
                npc.goal = if night { 0 } else { 1 };
                npc.search = None;
                npc.path.clear();
                npc.blocked = None;
                npc.blocked_ticks = 0;
                npc.cooldown = 0;
                npc.resting = false;
            }
        }
        for npc in &mut self.agents {
            if npc.resting || !chunks.is_active(npc.position) {
                continue;
            }
            if npc.cooldown > 0 {
                npc.cooldown -= 1;
                continue;
            }
            if npc.search.is_none() && npc.path.is_empty() {
                let origin = cell(level.layout, npc.position).unwrap_or(usize::MAX);
                npc.search = Some(PathSearch::new(
                    &level.navigation,
                    origin,
                    npc.route[npc.goal],
                    npc.blocked.take(),
                ));
            }
        }

        let mut budget = SEARCH_BUDGET;
        let count = self.agents.len();
        while budget > 0 {
            let Some(index) = (0..count)
                .map(|offset| (self.cursor + offset) % count)
                .find(|&index| {
                    let npc = &self.agents[index];
                    npc.search.is_some() && chunks.is_active(npc.position)
                })
            else {
                break;
            };
            self.cursor = (index + 1) % count;
            let npc = &mut self.agents[index];
            let mut work = 1;
            match npc
                .search
                .as_mut()
                .unwrap()
                .advance(&level.navigation, &mut work)
            {
                PathStatus::InProgress => {}
                PathStatus::Found(path) => {
                    npc.path = path.into();
                    npc.search = None;
                }
                PathStatus::Unreachable => {
                    npc.search = None;
                    npc.cooldown = WAIT_TICKS;
                }
            }
            budget -= 1 - work;
        }
    }

    pub(crate) fn step(&mut self, level: &Level, chunks: &ChunkView, player: Vec2, dt: Duration) {
        for index in 0..self.agents.len() {
            let (before, tail) = self.agents.split_at_mut(index);
            let (npc, after) = tail.split_first_mut().unwrap();
            npc.waiting = true;
            let Some(&next_cell) = npc.path.front() else {
                continue;
            };
            let mut target = center(level, next_cell);
            let mut direction = target - npc.position;
            if direction.length_squared() <= 1e-10 {
                npc.path.pop_front();
                let Some(&next_cell) = npc.path.front() else {
                    if self.night {
                        npc.resting = true;
                    } else {
                        npc.goal = (npc.goal + 1) % npc.route.len();
                    }
                    continue;
                };
                target = center(level, next_cell);
                direction = target - npc.position;
            }
            if !chunks.is_active(target) {
                continue;
            }
            let Some(walls) = chunks.collision(npc.position) else {
                continue;
            };
            let next = move_top_down(
                npc.position,
                Vec2::splat(HALF_SIZE),
                direction / (SPEED * dt.as_secs_f32()),
                SPEED,
                dt,
                level.layout.bounds(),
                &walls,
            );
            if !chunks.is_active(next) {
                continue;
            }
            let blocker = std::iter::once(player)
                .chain(
                    before
                        .iter()
                        .chain(after.iter())
                        .map(|other| other.position),
                )
                .find(|&position| {
                    (next - position).abs().max_element() < 2.0 * HALF_SIZE
                        && next.distance_squared(position)
                            <= npc.position.distance_squared(position)
                })
                .or_else(|| (next == npc.position).then_some(target));
            if let Some(position) = blocker {
                npc.blocked_ticks += 1;
                if npc.blocked_ticks >= WAIT_TICKS {
                    npc.blocked_ticks = 0;
                    npc.blocked = cell(level.layout, position);
                    npc.path.clear();
                }
                continue;
            }
            npc.sense.moved(next - npc.position);
            npc.position = next;
            npc.waiting = false;
            npc.blocked_ticks = 0;
        }
    }
}

fn center(level: &Level, id: usize) -> Vec2 {
    let (column, row) = level.navigation.coordinates(id).expect("validated cell");
    level.layout.cell_center(column as u32, row as u32)
}

fn cell(layout: MapLayout, p: Vec2) -> Option<usize> {
    let local = (p - layout.origin()) * Vec2::new(1.0, -1.0) / TILE;
    let (column, row) = (local.x as u32, local.y as u32);
    (column < layout.width && row < layout.height).then_some((row * layout.width + column) as usize)
}
