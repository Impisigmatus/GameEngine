# Игровые часы

Из корня репозитория запусти:

```bash
cargo test --locked -p topdown clock_matches_server_fixtures
```

Тест сравнивает время суток и номер дня с общей фикстурой Rust и Go.
В каталоге `examples/topdown` запусти ускоренный цикл:

```bash
cargo run --locked -p topdown -- --clock-rate 3600
```

На HUD меняются время и день, а освещение и расписание NPC следуют фазе суток.
