# Импорт уровня из Tiled

Из корня репозитория запусти проверку двух карт:

```bash
cargo run --locked -p import-platformer -- --check
```

Команда завершается успешно, когда сохранённый экспорт совпадает с исходными
картами. Для проверки редактирования открой
`examples/game/resources/maps/level-one.tmj` в Tiled и измени объект
`MovingPlatform` в копии ресурсов. Запусти импорт с `--maps` и `--output`
и сравни координаты в новом JSON. [Формат карт](../../docs/level-formats.md)
