# Примеры GameEngine

В таблице указан каталог с командой запуска и ожидаемым результатом.
Для Cargo-примеров команда выполняется из корня репозитория:

```bash
cargo run --locked --example <имя>
```

## Ядро и инструменты

| Возможность | Пример |
| --- | --- |
| Симуляция без окна и сверка replay | [headless](headless/README.md) |
| Фиксированный шаг и отрисовка | [fixed-step](fixed-step/README.md) |
| Ввод, привязки и режим окна | [input-window](input-window/README.md) |
| Геймпад, переназначение и меню | [Сценарий платформера](game/README.md#геймпад) |
| Математика и трансформации | [transforms](transforms/README.md) |
| ECS и запуск систем | [ecs](ecs/README.md) |
| Загрузка ресурсов | [assets](assets/README.md) |
| Сцены и префабы | [scenes-prefabs](scenes-prefabs/README.md) |
| Интерфейс | [ui](ui/README.md) |
| Виджеты, Unicode и локализация | [ui-localization](ui-localization/README.md) |
| Звук | [audio](audio/README.md) |
| Потоковое и позиционное аудио | [audio-2](audio-2/README.md) |
| Таймеры, твины и цепочки действий | [timeline](timeline/README.md) |
| Консоль, пауза и одиночный шаг | [diagnostics](diagnostics/README.md) |
| Профилирование | [profiling](profiling/README.md) |
| Нагрузочные сцены и интервалы показа | [frame-benchmark](frame-benchmark/README.md) |

## 2D и мир

| Возможность | Пример |
| --- | --- |
| Спрайты и атлас | [sprites-atlas](sprites-atlas/README.md) |
| Анимация | [animation](animation/README.md) |
| Эффекты Game Feel | [game-feel](game-feel/README.md) |
| Тайлмап | [tilemap](tilemap/README.md) |
| Импорт Tiled | [tiled-import](tiled-import/README.md) |
| Камера | [camera](camera/README.md) |
| Параллакс, преломление и маски | [parallax-effects](parallax-effects/README.md) |
| Нагрузочный прототип материальной среды | [materials-benchmark](materials-benchmark/README.md) |
| Материальная среда в офлайне и по сети | [materials](materials/README.md) |
| Физика платформера | [platform-physics](platform-physics/README.md) |
| Формы, иерархия и триггеры 2D | [physics-shapes](physics-shapes/README.md) |
| Контроллер платформера, лестницы и буфер прыжка | [platform-controller](platform-controller/README.md) |
| Хитбоксы, урон и проверка пути снаряда | [combat-2d](combat-2d/README.md) |
| Движение с видом сверху | [topdown-movement](topdown-movement/README.md) |
| Частицы | [particles](particles/README.md) |
| Свет и тени | [lighting](lighting/README.md) |
| WGSL-материалы, постобработка и переходы | [materials-post](materials-post/README.md) |
| Чанки | [chunks](chunks/README.md) |
| Навигация NPC | [navigation](navigation/README.md) |
| Генерация | [generation](generation/README.md) |
| Игровые часы | [world-clock](world-clock/README.md) |
| Инвентарь | [inventory](inventory/README.md) |
| Миникарта | [minimap](minimap/README.md) |

## Сеть

| Возможность | Пример |
| --- | --- |
| TCP-подключение | [connect](connect/README.md) |
| Буфер снимков | [snapshots](snapshots/README.md) |
| Лобби | [lobby](lobby/README.md) |
| Переподключение | [reconnect](reconnect/README.md) |
| Сохранение и восстановление | [save-restore](save-restore/README.md) |
| Независимый сервер на Python | [external-2d](external-2d/README.md) · [расширение и шаблон проекта](../docs/extensions.md) |

[Платформер](game/README.md) и [игра с видом сверху](topdown/README.md)
показывают совместную работу нескольких систем. Инструкции для Go-серверов
находятся в [server/README.md](server/README.md).

## Ручная проверка

Запускай оконные и звуковой примеры на Linux и Windows с графическим сеансом
и устройством вывода звука. Сверяй каждый результат с README примера. На Linux
сборке нужен пакет заголовков ALSA, например `libasound2-dev` в Debian и Ubuntu.
Релизные бинарники можно собрать командой `cargo build --release --examples --locked`
на каждой платформе. Минимальные примеры с ресурсами включают их в бинарник.
Бинарники можно перенести и запускать из другого каталога.
