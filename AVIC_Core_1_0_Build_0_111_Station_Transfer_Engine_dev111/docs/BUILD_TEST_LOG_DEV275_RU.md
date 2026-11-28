# AVIC Core — журнал DEV275 / Process Supervision & Recovery

Дата: 28.11.2026  
Ветка: drivers/modbus-rtu-c-worker-dev249  
База: 33d28020afee229e3baf48908787cd2884bc3637

## Цель

Усилить отказоустойчивость изолированных C/Rust Workers: зависание запроса, потеря IPC, аварийное завершение, отсутствие MQTT-событий при зависшем процессе и безопасное восстановление без двух процессов на одном serial port.

## Изменения

1. RustDriverWorker фиксирует failure_reason и termination_action.
2. И запись кадра в stdin, и ожидание ответа ограничены общим end-to-end monotonic deadline. Зависший на чтении stdin Worker не блокирует вызывающий поток: запись вынесена в отдельный daemon writer thread.
3. Тайм-аут IPC и ошибка записи stdin переводят Worker в failed state и запускают bounded terminate → wait → kill → wait.
4. Если процесс не завершился после kill, supervisor возвращает явную ошибку; Driver Manager не должен освобождать serial lease при неосвобождённом процессе.
5. Reader EOF/protocol failure также сохраняют результат завершения; stderr reader присоединяется с ограниченным ожиданием.
6. Добавлен health_check через get_status. Он использует обычный IPC timeout и при зависании завершает Worker.
7. RustDriverPointAdapter автоматически восстанавливает завершившийся процесс на следующем polling cycle, повышает generation и использует backoff 1–60 секунд.
8. MQTT C adapter выполняет health probe каждые 10 секунд даже при тишине в брокере, перезапускает аварийно завершившийся/зависший Worker с новым generation и backoff.
9. Добавлены тесты восстановления процесса, диагностики тайм-аута и зависшей записи stdin.
10. Исправлен timing race в Rust Modbus TCP late-response test.
11. Добавлен Windows COM normalizer self-test (9 сценариев).

## Безопасность восстановления

- Новый Worker не запускается, пока предыдущий процесс не подтверждён как завершённый.
- Для RTU это предотвращает конкурирующее владение COM/RS-485.
- Потеря MQTT broker connection не вызывает бесконечный restart: Paho остаётся жив и выполняет свой reconnect; restart предназначен для зависания/падения процесса.
- Повторная передача полевых команд не реализуется; текущие Workers остаются read-only.

## Приёмка

Изменения подготовлены для CI после завершения run #973. На момент записи локальный CI этого commit не запускался. Нельзя считать DEV275 принятым до полного Windows/Linux matrix.
Программный COM self-test проверяет нормализацию строк, но не открывает физический порт и не заменяет virtual COM/RS-485 hardware acceptance.

## Оставшиеся уровни отказоустойчивости

- Supervisor для самого AVIC Core service и автоматический recovery station runtime.
- Python xknx Worker ещё не реализован.
- Process-tree containment/Windows Job Objects для возможных будущих Workers, порождающих дочерние процессы.
- Durable command journal и безопасная сверка команд после рестарта (до появления write/control runtime).
- Long-running soak и физические тесты при обрыве кабеля, выключении устройства, блокировке COM, broker failover и reboot.

## Следующий этап

После зелёного CI — добавить controlled recovery на уровне Driver Manager для adapter thread crash без process death; затем расширить failure injection: kill during read, stdout EOF, stderr flood, process ignoring terminate, repeated start failures, COM lock contention, MQTT broker restart, stale generation and duplicate sequence.
