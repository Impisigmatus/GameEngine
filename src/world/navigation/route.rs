use super::{NavigationGrid, PathSearch, PathStatus};

const LOOKAHEAD: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct RouteOptions {
    /// Application revision of the grid and its coordinate mapping.
    pub revision: u64,
    /// Actor half width as a fraction of a square cell, from zero to one half.
    pub half_extent: f32,
    pub blocked: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RouteStatus {
    InProgress,
    Found(Vec<usize>),
    Unreachable,
    Stale,
}

/// Budgeted A* and conservative smoothing on a single grid. Routes contain the
/// starting and ending cell, with every waypoint at its cell center.
pub struct RouteSearch {
    search: Option<PathSearch>,
    path: Vec<usize>,
    smoothed: Vec<usize>,
    cursor: usize,
    options: RouteOptions,
    done: bool,
}

impl RouteSearch {
    pub fn new(grid: &NavigationGrid, origin: usize, goal: usize, options: RouteOptions) -> Self {
        let valid = (0.0..=0.5).contains(&options.half_extent);
        Self {
            search: valid.then(|| PathSearch::new(grid, origin, goal, options.blocked)),
            path: Vec::new(),
            smoothed: Vec::new(),
            cursor: 0,
            options,
            done: !valid,
        }
    }

    /// The caller must change `revision` when coordinates or passability change.
    /// Each heap pop, path predecessor and smoothing decision consumes one unit.
    pub fn advance(
        &mut self,
        grid: &NavigationGrid,
        revision: u64,
        budget: &mut usize,
    ) -> RouteStatus {
        if revision != self.options.revision {
            self.done = true;
            return RouteStatus::Stale;
        }
        if self.done {
            return RouteStatus::Unreachable;
        }
        if let Some(search) = self.search.as_mut() {
            match search.advance_inner(grid, budget, true) {
                PathStatus::Found(path) => {
                    self.smoothed.push(path[0]);
                    self.path = path;
                    self.search = None;
                }
                PathStatus::InProgress => return RouteStatus::InProgress,
                PathStatus::Unreachable => {
                    self.done = true;
                    return RouteStatus::Unreachable;
                }
            }
        }
        while self.cursor + 1 < self.path.len() && *budget > 0 {
            *budget -= 1;
            let limit = (self.cursor + LOOKAHEAD).min(self.path.len() - 1);
            let start = self.path[self.cursor];
            self.cursor = (self.cursor + 2..=limit)
                .rev()
                .find(|&index| shortcut(grid, start, self.path[index], self.options))
                .unwrap_or(self.cursor + 1);
            self.smoothed.push(self.path[self.cursor]);
        }
        if self.cursor + 1 == self.path.len() {
            self.done = true;
            RouteStatus::Found(std::mem::take(&mut self.smoothed))
        } else {
            RouteStatus::InProgress
        }
    }
}

fn shortcut(grid: &NavigationGrid, a: usize, b: usize, options: RouteOptions) -> bool {
    let (ax, ay) = grid.coordinates(a).unwrap();
    let (bx, by) = grid.coordinates(b).unwrap();
    let start = [ax as f32 + 0.5, ay as f32 + 0.5];
    let end = [bx as f32 + 0.5, by as f32 + 0.5];
    // Within a minimum-cost region, the direct distance cannot cost more than
    // the original steps. Reject even partial contact with higher-cost cells.
    for y in ay.min(by)..=ay.max(by) {
        for x in ax.min(bx)..=ax.max(bx) {
            let cell = grid.cell(x, y).unwrap();
            if (u32::from(grid.costs[cell]) != grid.minimum || options.blocked == Some(cell))
                && intersects(start, end, [x as f32, y as f32], options.half_extent)
            {
                return false;
            }
        }
    }
    true
}

fn intersects(start: [f32; 2], end: [f32; 2], cell: [f32; 2], half: f32) -> bool {
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for axis in 0..2 {
        let displacement = end[axis] - start[axis];
        let min = cell[axis] - half;
        let max = cell[axis] + 1.0 + half;
        if displacement == 0.0 {
            if start[axis] < min || start[axis] > max {
                return false;
            }
        } else {
            let a = (min - start[axis]) / displacement;
            let b = (max - start[axis]) / displacement;
            lo = lo.max(a.min(b));
            hi = hi.min(a.max(b));
            if lo > hi {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        rows: Vec<String>,
        origin: usize,
        goal: usize,
        reachable: bool,
        min_waypoints: Option<usize>,
        max_waypoints: Option<usize>,
        forbidden: Option<usize>,
    }

    #[test]
    fn weighted_and_clearance_cases_match_the_shared_fixture() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../examples/server/cmd/topdown/route-cases.json"
        ))
        .unwrap();
        for case in cases {
            let grid = NavigationGrid::new(
                case.rows[0].len(),
                case.rows.len(),
                case.rows
                    .iter()
                    .flat_map(|row| row.bytes())
                    .map(|tile| match tile {
                        b'#' => 0,
                        b'~' => 3,
                        _ => 1,
                    })
                    .collect(),
            )
            .unwrap();
            let options = RouteOptions {
                half_extent: 0.34,
                revision: 1,
                blocked: None,
            };
            let mut search = RouteSearch::new(&grid, case.origin, case.goal, options);
            let result = (0..256)
                .find_map(|_| {
                    let mut budget = 1;
                    match search.advance(&grid, 1, &mut budget) {
                        RouteStatus::InProgress => None,
                        status => Some(status),
                    }
                })
                .expect("fixture fits within a finite number of one-unit ticks");
            match result {
                RouteStatus::Found(path) => {
                    assert!(case.reachable, "{}", case.name);
                    assert_eq!(path.first(), Some(&case.origin));
                    assert_eq!(path.last(), Some(&case.goal));
                    assert!(
                        case.min_waypoints.is_none_or(|min| path.len() >= min),
                        "{}: {path:?}",
                        case.name
                    );
                    assert!(
                        case.max_waypoints.is_none_or(|max| path.len() <= max),
                        "{}: {path:?}",
                        case.name
                    );
                    if let Some(cell) = case.forbidden {
                        let (x, y) = grid.coordinates(cell).unwrap();
                        let center = |i| {
                            let (x, y) = grid.coordinates(i).unwrap();
                            [x as f32 + 0.5, y as f32 + 0.5]
                        };
                        assert!(
                            path.windows(2).all(|p| !intersects(
                                center(p[0]),
                                center(p[1]),
                                [x as f32, y as f32],
                                options.half_extent
                            )),
                            "{}: {path:?}",
                            case.name
                        );
                    }
                }
                RouteStatus::Unreachable => assert!(!case.reachable, "{}", case.name),
                _ => panic!("{}: {result:?}", case.name),
            }
        }
    }

    #[test]
    fn changing_the_grid_revision_retires_incremental_work() {
        let grid = NavigationGrid::new(8, 1, vec![1; 8]).unwrap();
        let mut route = RouteSearch::new(
            &grid,
            0,
            7,
            RouteOptions {
                half_extent: 0.34,
                blocked: None,
                revision: 1,
            },
        );
        let mut budget = 1;
        assert_eq!(
            route.advance(&grid, 1, &mut budget),
            RouteStatus::InProgress
        );
        assert_eq!(budget, 0);
        let mut budget = 64;
        assert_eq!(route.advance(&grid, 2, &mut budget), RouteStatus::Stale);
        assert_eq!(budget, 64);
    }
}
