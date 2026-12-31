# Первый проект

Подготовь Rust stable и системные зависимости по [инструкции установки](../README.md#установка).
Из каталога, где находится checkout `GameEngine`, создай соседний проект.

```bash
cargo new first-game --edition 2024
cd first-game
```

Замени `Cargo.toml` следующим содержимым. Путь к движку считается от этого файла.

```toml
[package]
name = "first-game"
version = "0.1.0"
edition = "2024"

[dependencies]
game-engine = { path = "../GameEngine" }
tokio = { version = "1", features = ["rt", "net", "time"] }
```

Сохрани этот код в `src/main.rs`.

```rust
use game_engine::{Context, Engine, Game, InputButton, KeyCode, Renderer};

struct FirstGame {
    renderer: Option<Renderer>,
    runtime: tokio::runtime::Runtime,
    alternate_color: bool,
}

impl Game for FirstGame {
    fn start(&mut self, ctx: &mut Context) {
        match self.runtime.block_on(Renderer::new(ctx.window())) {
            Ok(renderer) => self.renderer = Some(renderer),
            Err(error) => ctx.request_exit_with_error(error.into()),
        }
    }

    fn update(&mut self, ctx: &mut Context) {
        if ctx.input().action("change-color").pressed {
            self.alternate_color = !self.alternate_color;
        }
        if ctx.input().action("quit").pressed {
            ctx.request_exit();
        }
    }

    fn render(&mut self, ctx: &mut Context) {
        let color = if self.alternate_color {
            [0.35, 0.08, 0.12, 1.0]
        } else {
            [0.04, 0.14, 0.25, 1.0]
        };
        if let Some(renderer) = &mut self.renderer {
            if let Err(error) = renderer.render(color, None) {
                ctx.request_exit_with_error(error.into());
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let game = FirstGame {
        renderer: None,
        runtime,
        alternate_color: false,
    };

    Engine::new()
        .with_title("First Game")
        .with_size(640, 360)
        .with_action_binding("change-color", InputButton::Key(KeyCode::Space))
        .with_action_binding("quit", InputButton::Key(KeyCode::Escape))
        .run(game)?;
    Ok(())
}
```

```bash
cargo run
```

Первый запуск создаст `Cargo.lock`. Для последующих сборок с теми же версиями
зависимостей используй `cargo run --locked`.

В окне **First Game** пробел меняет цвет фона, Escape закрывает окно.
Нужен графический сеанс с доступным адаптером. `start` инициализирует рендерер
после создания окна, а `render` отправляет кадры, включая первый кадр на Wayland.
`update` читает событие нажатия, поэтому удержание пробела само по себе цвет не меняет.

[Кадровый цикл](frame-loop.md) · [Карта компонентов](README.md)
