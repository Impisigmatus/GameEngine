# Процедурная генерация

Из корня репозитория запусти детерминированную проверку:

```bash
cargo test --locked -p topdown generation_matches_shared_fixtures
```

Тест сравнивает ID и содержимое карты с общей фикстурой Rust и Go.
Чтобы увидеть карту с seed 42, выполни в каталоге `examples/topdown`:

```bash
cargo run --locked -p topdown -- --seed 42
```

Ожидаемый результат — одинаковая геометрия при повторном запуске с тем же seed.
