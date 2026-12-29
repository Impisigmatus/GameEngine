# Сторонний 2D-клиент

Самостоятельный пример `examples/external-2d` использует публичный API
движка. Свой загрузчик читает описание маркера, свой компонент ECS задаёт
скорость, а координаты приходят из игрового сообщения от Python-сервера.
Для запуска из каталога примера нужен `protoc` и Python-пакет `protobuf`.

```bash
cd examples/external-2d
python3 -m venv /tmp/gameengine-external-python
/tmp/gameengine-external-python/bin/pip install -r requirements.txt
protoc --proto_path=proto --python_out=. proto/game.proto
/tmp/gameengine-external-python/bin/python server.py
```

Во втором терминале из того же каталога:

```bash
cargo run --locked -- 127.0.0.1:7778
```

Скрипт `check-peer.py` собирает отдельную копию клиента за пределами
репозитория и запускает проверку с временным Python-сервером. Формат
сетевых кадров и рукопожатие описаны в [сетевом контракте](../../docs/network-contract.md).
