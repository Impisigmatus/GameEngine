# Стабильный API GameEngine 1.x

Точка входа Rust API — публичные типы, трейты и функции из
`game_engine`. Совместимость по SemVer распространяется на их
документированное поведение. Несовместимое изменение требует новой
мажорной версии. Внутренние модули, структура бинарников и форматы
экспериментальных измерений могут меняться между выпусками.

| Область | Точки входа |
| --- | --- |
| Цикл и ввод | `Engine`, `Game`, `Context`, `InputState`, `FrameProfile`, `GamepadId`, `GamepadBinding`, `GamepadDeadZones` |
| ECS и сцены | `World`, `Entity`, `Schedule`, `Transform`, `SceneDocument`, `PrefabDocument`, `SceneSlot` |
| Ресурсы и звук | `AssetStore`, `AssetId`, `AudioMixer`, `AudioClip`, `PlaybackSettings` |
| Отрисовка | `Renderer`, `RendererOptions`, `Sprite`, `Animator`, `Tilemap`, `Camera2d`, `Lighting2d`, `ParticleSystem2d` |
| Физика и навигация | `Physics2d`, `Collider2d`, `RigidBody2d`, `move_top_down`, `NavigationGrid` |
| UI и инвентарь | `UiFrame`, `UiState`, `UiFocus`, `Inventory`, `InventoryGrid`, `MinimapView` |
| Сеть | `TcpConnection`, `SessionWorker`, `Reconnect`, `SnapshotBuffer` |

Документацию всех публичных типов и методов можно собрать командой
`cargo doc --locked -p game-engine --no-deps --open`.
Каждый сценарий из [каталога примеров](../examples/README.md) показывает
использование соответствующего API.

## Версии данных

| Данные | Поддержка в v1.0 |
| --- | --- |
| Сцены и префабы | JSON v1. Игра задаёт схему поля `data`. |
| Инвентарь | JSON v1. Игра задаёт ID предметов и ограничения стеков. |
| Экспорт сетевого уровня платформера | JSON v1. Импортёр проверяет согласованность исходных карт и экспорта. |
| Серверное сохранение платформера | Версия 1. Клиент восстанавливает прогресс через сервер. |
| Серверное сохранение topdown | Версия 2. При чтении v1 сохраняются открытые сундуки и создаётся пустой набор профилей. |
| Одиночное сохранение topdown | Версия 1. Слоты инвентаря и открытые сундуки сохраняются вместе. |

Схемы сцен и экспорта описаны в [форматах уровней](level-formats.md).
TCP-кадрирование описано в [сетевом контракте](network-contract.md).
Рукопожатие, схемы Protobuf, комнаты, профили, генерация и игровые часы
принадлежат соответствующим примерам. Их версии согласуются между
клиентом и сервером каждой игры.
