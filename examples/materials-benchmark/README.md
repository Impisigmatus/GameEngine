# Прототип материальной среды 2D

Пример сравнивает три модели воды, песка, гравия и снега на сетке
256×256. Можно запустить CPU без графических зависимостей. GPU использует
вычислительный проход без окна.

```bash
cargo run --release --locked --no-default-features --example materials-benchmark -- cpu
cargo run --release --locked --example materials-benchmark -- both 240 1201 19 0
cargo test --locked --example materials-benchmark gpu_matches_cpu -- --ignored
```

Аргументы после режима задают число тиков прогрева, число измеренных тиков,
seed и поворот порядка сценариев (0–2). Все режимы выводят отчёт JSON.
Режим `both` проверяет совпадение полного состояния CPU и GPU на первых
24 тиках каждой модели. Для сравнения итогового состояния отчёт содержит CRC32.

[Методика замера, ограничения и выбор модели](../../docs/materials-benchmark.md).
