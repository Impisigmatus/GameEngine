# Подключение TCP

Из корня репозитория запусти:

```bash
cargo run --locked --example connect
```

Пример запускает временный сервер на loopback и обменивается двумя кадрами через
`TcpConnection`. Ожидаемый результат — `Connected and received pong` и завершение
процесса. Проверка занимает не более трёх секунд.

Обмен Protobuf с сервером на другом языке показан в [external-2d](../external-2d/README.md).
