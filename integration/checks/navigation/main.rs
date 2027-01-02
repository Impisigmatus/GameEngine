use game_engine::{NavigationGrid, PathSearch, PathStatus};

#[test]
fn main() {
    let grid = NavigationGrid::new(3, 3, vec![1, 0, 1, 1, 0, 1, 1, 1, 1]).unwrap();
    let start = grid.cell(0, 0).unwrap();
    let goal = grid.cell(2, 0).unwrap();
    let mut search = PathSearch::new(&grid, start, goal, None);
    for _ in 0..20 {
        match search.advance(&grid, &mut 1) {
            PathStatus::Found(path) => {
                let route: Vec<_> = path
                    .iter()
                    .map(|&cell| grid.coordinates(cell).unwrap())
                    .collect();
                assert!(route.contains(&(1, 2)));
                assert_eq!(route.last(), Some(&(2, 0)));
                println!("NPC route: {route:?}");
                return;
            }
            PathStatus::InProgress => {}
            PathStatus::Unreachable => break,
        }
    }
    panic!("Expected a route");
}
