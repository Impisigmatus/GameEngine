# Диагностика разработчика

Из корня движка запусти:

```bash
cargo run --locked --features diagnostics --example diagnostics
```

Симуляция начинается на паузе, счётчик показывает 0. Введи `pause`,
`inspect`, `step`, `inspect` и `resume`, подтверждая каждую команду
через Enter. После `step` счётчик увеличится до 1 и останется на этом
значении до следующей команды шага или продолжения. Координата `x`
изменится. На паузе попробуй `set speed 0.7` и `get speed`.
`x` доступна для чтения. F2 сворачивает и открывает консоль, Escape
закрывает окно.

Чтобы проверить локальный отчёт о Rust panic, запусти отдельно:

```bash
cargo run --locked --features diagnostics --example diagnostics -- --panic-report build/diagnostics
```

Команда намеренно завершается с ошибкой. Путь к JSON выводится в
терминал. В поле `message` будет `[redacted]`.

[Руководство по диагностике](../../docs/diagnostics.md)
