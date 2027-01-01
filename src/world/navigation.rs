use std::{cmp::Reverse, collections::BinaryHeap};

mod route;
pub use route::{RouteOptions, RouteSearch, RouteStatus};

/// A finite row-major grid. Zero means blocked, other values are entry costs.
#[derive(Clone, Debug)]
pub struct NavigationGrid {
    width: usize,
    costs: Vec<u8>,
    minimum: u32,
}

impl NavigationGrid {
    pub fn new(width: usize, height: usize, costs: Vec<u8>) -> Option<Self> {
        if width == 0
            || height == 0
            || width.checked_mul(height)? != costs.len()
            || costs.len() > u16::MAX as usize
        {
            return None;
        }
        let minimum = u32::from(
            costs
                .iter()
                .copied()
                .filter(|&cost| cost != 0)
                .min()
                .unwrap_or(1),
        );
        Some(Self {
            width,
            costs,
            minimum,
        })
    }

    pub fn cell(&self, column: usize, row: usize) -> Option<usize> {
        (column < self.width && row < self.costs.len() / self.width)
            .then(|| row * self.width + column)
    }

    pub fn coordinates(&self, cell: usize) -> Option<(usize, usize)> {
        (cell < self.costs.len()).then(|| (cell % self.width, cell / self.width))
    }

    pub fn is_walkable(&self, cell: usize) -> bool {
        self.costs.get(cell).is_some_and(|&cost| cost != 0)
    }

    fn distance(&self, a: usize, b: usize) -> u32 {
        let dx = (a % self.width).abs_diff(b % self.width) as u32;
        let dy = (a / self.width).abs_diff(b / self.width) as u32;
        (10 * dx.max(dy) + 4 * dx.min(dy)) * self.minimum
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PathStatus {
    InProgress,
    Found(Vec<usize>),
    Unreachable,
}

/// Incremental A*. Each open-queue pop, including a stale one, uses one unit
/// of work. Start a new search when the navigation grid changes.
pub struct PathSearch {
    origin: usize,
    goal: usize,
    blocked: Option<usize>,
    open: BinaryHeap<Reverse<(u32, usize, u32)>>,
    scores: Vec<u32>,
    previous: Vec<usize>,
    done: bool,
    trace: Option<Vec<usize>>,
}

impl PathSearch {
    pub fn new(grid: &NavigationGrid, origin: usize, goal: usize, blocked: Option<usize>) -> Self {
        let mut search = Self {
            origin,
            goal,
            blocked,
            open: BinaryHeap::new(),
            scores: vec![u32::MAX; grid.costs.len()],
            previous: vec![usize::MAX; grid.costs.len()],
            done: false,
            trace: None,
        };
        if grid.is_walkable(origin) && grid.is_walkable(goal) && blocked != Some(goal) {
            search.scores[origin] = 0;
            search
                .open
                .push(Reverse((grid.distance(origin, goal), origin, 0)));
        }
        search
    }

    /// Advance the search and debit a shared caller-supplied work budget.
    /// A completed search is consumed. Subsequent calls return Unreachable.
    pub fn advance(&mut self, grid: &NavigationGrid, budget: &mut usize) -> PathStatus {
        self.advance_inner(grid, budget, false)
    }

    fn advance_inner(
        &mut self,
        grid: &NavigationGrid,
        budget: &mut usize,
        for_route: bool,
    ) -> PathStatus {
        if self.done || self.scores.len() != grid.costs.len() {
            return PathStatus::Unreachable;
        }
        if self.trace.is_some() {
            return self.trace_path(budget, for_route);
        }
        while *budget > 0 {
            let Some(Reverse((_, cell, cost))) = self.open.pop() else {
                break;
            };
            *budget -= 1;
            if self.scores[cell] != cost {
                continue;
            }
            if cell == self.goal {
                self.trace = Some(vec![cell]);
                return self.trace_path(budget, for_route);
            }
            let (x, y) = grid.coordinates(cell).unwrap();
            let walkable = |dx, dy| {
                grid.cell(x.checked_add_signed(dx)?, y.checked_add_signed(dy)?)
                    .filter(|&id| grid.is_walkable(id) && self.blocked != Some(id))
            };
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let diagonal = dx != 0 && dy != 0;
                    let Some(next) = walkable(dx, dy) else {
                        continue;
                    };
                    let mut weight = grid.costs[next];
                    if diagonal {
                        let (Some(side_x), Some(side_y)) = (walkable(dx, 0), walkable(0, dy))
                        else {
                            continue;
                        };
                        if for_route {
                            weight = weight.max(grid.costs[side_x]).max(grid.costs[side_y]);
                        }
                    }
                    let next_cost = cost + if diagonal { 14 } else { 10 } * u32::from(weight);
                    if next_cost < self.scores[next] {
                        self.scores[next] = next_cost;
                        self.previous[next] = cell;
                        self.open.push(Reverse((
                            next_cost + grid.distance(next, self.goal),
                            next,
                            next_cost,
                        )));
                    }
                }
            }
        }
        if self.open.is_empty() {
            self.done = true;
            PathStatus::Unreachable
        } else {
            PathStatus::InProgress
        }
    }
    fn trace_path(&mut self, budget: &mut usize, bounded: bool) -> PathStatus {
        let path = self.trace.as_mut().unwrap();
        while *path.last().unwrap() != self.origin {
            if bounded {
                if *budget == 0 {
                    return PathStatus::InProgress;
                }
                *budget -= 1;
            }
            path.push(self.previous[*path.last().unwrap()]);
        }
        let mut path = self.trace.take().unwrap();
        path.reverse();
        self.done = true;
        PathStatus::Found(path)
    }
}
