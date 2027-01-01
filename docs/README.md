# Документация GameEngine

Начни с [первого проекта](first-project.md). Он открывает окно и связывает ввод
с отрисовкой через публичный API.

| Область | Руководство |
| --- | --- |
| Цикл и ввод | [Кадровый цикл](frame-loop.md) |
| ECS и сцены | [Мир](components/world.md) |
| Ресурсы и звук | [Ресурсы и звук](components/assets-audio.md) |
| Отрисовка | [Отрисовка 2D](components/rendering.md) |
| Физика и навигация | [Физика и навигация](components/physics-navigation.md) |
| UI и инвентарь | [Интерфейс](components/ui.md) |
| Сеть | [Сеть](components/network.md) |

[Политика совместимости](stable-api.md) · [Форматы уровней](level-formats.md) ·
[Каталог примеров](../examples/README.md) ·
[Протокол оценки удобства](v1.9-usability.md) ·
[Руководство расширения](extensions.md) ·
[Диагностика разработчика](diagnostics.md) ·
[Измерение кадра](frame-benchmark.md) · [Проверки декодеров](decoder-checks.md) · [Эффекты 2D](effects-2d.md) · [Прототип материалов](materials-benchmark.md) · [Материальная среда](materials.md) · [Восприятие NPC](perception.md)

Справочник по сигнатурам и типам можно открыть из checkout движка.

```bash
cargo doc --locked -p game-engine --no-deps --open
```
