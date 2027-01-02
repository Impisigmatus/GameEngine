# Сторонний 2D-клиент

Пример состоит из Rust-приложения, библиотеки `marker-module` и Python-сервера.
Библиотека добавляет компонент движения, систему ECS и загрузчик сцены.
Приложение декодирует Protobuf и передаёт координаты маркера библиотеке.

## Создать самостоятельный проект

Из корня GameEngine создай проект рядом с checkout.

```bash
python3 templates/external-2d/create-project.py ../marker-game --engine .
cd ../marker-game
```

Команды ниже подходят для созданной копии и для запуска из
`templates/external-2d` внутри репозитория.

## Локальный запуск

```bash
cargo run --locked --no-default-features
```

Откроется окно с цветным фоном. Escape закроет его.
Эта конфигурация собирается без библиотеки маркера и Protobuf.

## Запуск с Python-сервером

Подготовь Python и `protoc`. В Linux из каталога проекта запусти:

```bash
python3 -m venv .venv
.venv/bin/python -m pip install -r requirements.txt
protoc --proto_path=proto --python_out=. proto/game.proto
.venv/bin/python server.py
```

В Windows вместо `.venv/bin/python` используй `.venv\Scripts\python.exe`.
Во втором терминале из того же каталога:

```bash
cargo run --locked -- 127.0.0.1:7778
```

Клиент получит начальную позицию, откроет окно и покажет движущийся маркер.
В режиме `--check` клиент проверяет протокол и загружает сцену без окна.
Для автоматической проверки обеих конфигураций и обмена с Python
запусти `python check-peer.py` из `templates/external-2d` в checkout
движка. Используй Python из виртуального окружения, в котором уже
установлены зависимости из `requirements.txt`.

[Руководство расширения](https://github.com/Impisigmatus/GameEngine/blob/master/docs/extensions.md) ·
[Сетевой контракт](https://github.com/Impisigmatus/GameEngine/blob/master/docs/network-contract.md)
