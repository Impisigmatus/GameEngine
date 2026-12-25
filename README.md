# GameEngine

## Сетевой пример

Запусти Go-сервер из корня репозитория в отдельном терминале.

```bash
(cd examples/server && go run .)
```

После сообщения `Listening on 127.0.0.1:7777` запусти игру во втором терминале.

```bash
cargo run --locked -p game -- --server 127.0.0.1:7777
```

Игра выводит подтверждение подключения, ответ на эхо-запрос и задержку RTT.
При остановке сервера игра сообщает об отключении и продолжает работать.
Флаг `-listen` меняет адрес прослушивания сервера. Без `--server` игра запускается локально.

## Сетевой протокол

Игровая схема находится в `examples/proto/network.proto`. TCP-кадр начинается с
четырёхбайтовой беззнаковой длины в big-endian, за которой следует пакет Protobuf
размером от 1 до 65 536 байт. Клиент отправляет `Hello`, сервер отвечает `Welcome`.
Обе стороны проверяют версию протокола. Новые поля получают свободные номера.
Номера удалённых полей резервируются, а несовместимые изменения требуют новой
версии протокола.

Rust генерирует типы при сборке с помощью `prost-build` и встроенного `protoc`.
Для обновления Go-типов используется `protoc` 3.21.12 и `protoc-gen-go` 1.36.5.

```bash
go install google.golang.org/protobuf/cmd/protoc-gen-go@v1.36.5
protoc -I examples/proto \
  --plugin=protoc-gen-go="$(go env GOPATH)/bin/protoc-gen-go" \
  --go_out=examples/server/protocol --go_opt=paths=source_relative \
  examples/proto/network.proto
```

Интеграционный тест запускает Go-сервер на свободном loopback-порту и проверяет
совместимость сообщений в обе стороны.

```bash
server_bin="$(mktemp -d)/game-server"
(cd examples/server && go build -o "$server_bin" .)
GAME_SERVER_BIN="$server_bin" cargo test --locked -p game rust_and_go_exchange_protobuf -- --ignored
```
