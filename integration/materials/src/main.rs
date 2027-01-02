mod network;

use std::{cell::RefCell, error::Error, net::SocketAddr, path::Path, rc::Rc, time::Duration};

use game_engine::{
    Camera2d, Context, Engine, Game, InputButton, KeyCode, MATERIAL_SIDE, MaterialCatalog,
    MaterialGrid, MouseButton, ParticleBurst2d, ParticleSystem2d, Renderer, TextRun, UiFrame,
    UiItem, UiPanel, UiRect, UiResponse, Vec2, World, logical_viewport,
};

use network::Network;

fn catalog() -> MaterialCatalog {
    MaterialCatalog::from_json(
        Path::new("catalog.json"),
        include_bytes!("../resources/catalog.json"),
    )
    .expect("bundled materials catalog must be valid")
}

const COLORS: [[f32; 4]; 7] = [
    [0.03, 0.045, 0.07, 1.0],
    [0.06, 0.47, 0.85, 1.0],
    [0.06, 0.68, 0.55, 1.0],
    [0.90, 0.61, 0.19, 1.0],
    [0.51, 0.43, 0.38, 1.0],
    [0.86, 0.94, 1.0, 1.0],
    [0.22, 0.26, 0.35, 1.0],
];

enum Field {
    Offline(Box<MaterialGrid>),
    Online(Network),
}

struct Demo {
    field: Field,
    renderer: Option<Renderer>,
    world: World,
    particles: ParticleSystem2d,
    material: u8,
    sequence: u64,
    limit: Option<u32>,
    frames: u32,
    failure: Rc<RefCell<Option<Box<dyn Error>>>>,
}

impl Game for Demo {
    fn start(&mut self, ctx: &mut Context) {
        let renderer = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| -> Box<dyn Error> { Box::new(error) })
            .and_then(|runtime| {
                runtime
                    .block_on(Renderer::new(ctx.window()))
                    .map_err(Into::into)
            });
        match renderer {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => {
                self.failure.replace(Some(error));
                ctx.request_exit();
            }
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context) {
        let input = ctx.input();
        for (index, key) in [
            KeyCode::Digit0,
            KeyCode::Digit1,
            KeyCode::Digit2,
            KeyCode::Digit3,
            KeyCode::Digit4,
            KeyCode::Digit5,
            KeyCode::Digit6,
        ]
        .into_iter()
        .enumerate()
        {
            if input.button(InputButton::Key(key)).pressed {
                self.material = index as u8;
            }
        }
        let viewport = logical_viewport(input.window_size(), input.scale_factor());
        let board = board(viewport);
        let button = input.button(InputButton::Mouse(MouseButton::Left));
        if (button.held || button.pressed)
            && self.sequence < u64::MAX
            && let Some(cursor) = input.cursor_position_logical()
            && let Some(cell) = cell_at(board, Vec2::new(cursor.x as f32, cursor.y as f32))
        {
            self.sequence += 1;
            match &mut self.field {
                Field::Offline(grid) => {
                    let _ = grid.set_cell(cell.0, cell.1, self.material);
                }
                Field::Online(network) => {
                    network.paint(self.sequence, cell.0, cell.1, self.material)
                }
            }
            if self.material != 0
                && self.sequence.is_multiple_of(3)
                && let Some(origin) = input.cursor_position_physical().and_then(|cursor| {
                    Camera2d::default()
                        .projection()
                        .screen_to_world(cursor, input.window_size())
                })
            {
                self.particles.emit(
                    origin,
                    ParticleBurst2d {
                        count: 3,
                        lifetime: Duration::from_millis(220),
                        velocity: Vec2::Y * 0.12,
                        spread: Vec2::splat(0.18),
                        acceleration: -Vec2::Y * 0.6,
                        size: [0.015, 0.005],
                        start_color: COLORS[self.material as usize],
                        end_color: [1.0, 1.0, 1.0, 0.0],
                    },
                );
            }
        }
        if let Field::Offline(grid) = &mut self.field {
            grid.step();
        }
        self.particles.update(ctx.fixed_timestep());
    }

    fn render(&mut self, ctx: &mut Context) {
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let viewport = logical_viewport(ctx.input().window_size(), ctx.input().scale_factor());
        let remote;
        let (cells, status) = match &self.field {
            Field::Offline(grid) => (Some(grid.cells()), "OFFLINE"),
            Field::Online(network) => {
                if let Some(error) = &*network.error.borrow() {
                    self.failure
                        .replace(Some(std::io::Error::other(error.clone()).into()));
                    ctx.request_exit();
                    return;
                }
                remote = network.grid.borrow();
                (
                    remote.as_deref(),
                    if remote.is_some() {
                        "ONLINE"
                    } else {
                        "CONNECTING"
                    },
                )
            }
        };
        let mut frame = UiFrame::default();
        if let Some(cells) = cells {
            draw_cells(&mut frame, board(viewport), cells);
        }
        let label = format!(
            "{status}   PAINT: LEFT MOUSE   MATERIAL: {} (0-6)",
            self.material
        );
        frame.items.push(UiItem::Text(TextRun {
            text: &label,
            position: Vec2::splat(8.0),
            scale: 1.0,
            color: [0.9, 0.94, 1.0, 1.0],
        }));
        if let Err(error) = renderer.render_tilemap_with_particles(
            [0.03, 0.045, 0.07, 1.0],
            (&self.world, None),
            Camera2d::default().projection(),
            &[],
            (&frame, UiResponse::default()),
            &self.particles,
        ) {
            ctx.request_exit_with_error(error.into());
        }
        if cells.is_some() {
            self.frames += 1;
        }
        if self.limit.is_some_and(|limit| self.frames >= limit) {
            ctx.request_exit();
        }
    }
}

fn board(viewport: Vec2) -> UiRect {
    let side = viewport.x.min(viewport.y - 28.0).max(0.0);
    UiRect {
        position: Vec2::new((viewport.x - side) * 0.5, 24.0),
        size: Vec2::splat(side),
    }
}

fn cell_at(rect: UiRect, cursor: Vec2) -> Option<(usize, usize)> {
    if !rect.contains(cursor) {
        return None;
    }
    let position = (cursor - rect.position) / rect.size * MATERIAL_SIDE as f32;
    let (x, y) = (position.x as usize, position.y as usize);
    (x > 0 && y > 0 && x < MATERIAL_SIDE - 1 && y < MATERIAL_SIDE - 1).then_some((x, y))
}

fn draw_cells(frame: &mut UiFrame<'_>, rect: UiRect, cells: &[u8]) {
    let scale = rect.size.x / MATERIAL_SIDE as f32;
    for (row, cells) in cells.as_chunks::<MATERIAL_SIDE>().0.iter().enumerate() {
        let mut start = 0;
        while start < cells.len() {
            let id = cells[start];
            let end = start
                + cells[start..]
                    .iter()
                    .take_while(|&&next| next == id)
                    .count();
            if id != 0 {
                frame.items.push(UiItem::Panel(UiPanel {
                    rect: UiRect {
                        position: rect.position + Vec2::new(start as f32, row as f32) * scale,
                        size: Vec2::new((end - start) as f32 * scale, scale),
                    },
                    color: COLORS.get(id as usize).copied().unwrap_or(COLORS[6]),
                }));
            }
            start = end;
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut address = None::<SocketAddr>;
    let mut limit = None::<u32>;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--connect" => address = Some(args.next().ok_or("missing address")?.parse()?),
            "--frames" => limit = Some(args.next().ok_or("missing frame count")?.parse()?),
            _ => return Err(format!("unknown argument {argument}").into()),
        }
    }
    let field = if let Some(address) = address {
        Field::Online(Network::start(address, catalog())?)
    } else {
        let mut grid = MaterialGrid::new(catalog(), 19);
        for x in 40..205 {
            grid.set_cell(x, 180, 6)?;
        }
        for y in 35..52 {
            for x in 70..105 {
                grid.set_cell(x, y, 3)?;
            }
            for x in 140..177 {
                grid.set_cell(x, y, 1)?;
            }
        }
        Field::Offline(Box::new(grid))
    };
    let failure = Rc::new(RefCell::new(None));
    let demo = Demo {
        field,
        renderer: None,
        world: World::new(),
        particles: ParticleSystem2d::new(192, 49),
        material: 1,
        sequence: 0,
        limit,
        frames: 0,
        failure: failure.clone(),
    };
    Engine::new()
        .with_title("Materials 2D")
        .with_size(640, 640)
        .with_max_fixed_steps(4)
        .run(demo)?;
    failure.take().map_or(Ok(()), Err)
}
