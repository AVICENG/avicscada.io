# DEV348H — Bounded Point Sequence Tracker

Дата: 01.12.2026  
Статус: Draft implementation foundation  
База: DEV348G / PR #93

## 1. Три независимые последовательности

В AVIC не смешиваются:
1. Worker frame sequence — порядок кадров конкретной аутентифицированной Worker IPC session.
2. Point sequence — порядок принятых samples конкретной точки в одном Station Generation.
3. Native source sequence — номер/счётчик, предоставленный полевым устройством или протоколом.

DEV348H реализует только пункт 2. Он не использует frame sequence и не интерпретирует native source sequence.

## 2. Семантика Point Class

Tracker получает SequenceSemantics исключительно из Manifest-resolved Point Class Registry:
- MonotonicOnly: номер должен строго возрастать. Числовой разрыв сохраняется как диагностическое наблюдение, но не доказывает потерю — Worker/устройство может подавлять неизменившиеся значения.
- ContiguousExpected: descriptor гарантирует каждую emission/window. Разрыв sequence после первого принятого sample — подтверждённая потеря point samples.

Первый полученный номер может быть любым положительным значением. Отсутствие предыдущего cursor не трактуется как потеря неизвестного количества samples.

Дубликат или уменьшение номера отклоняются; cursor не меняется. При подтверждённом gap новый валидный sample принимается, cursor продвигается, а gap возвращается вызывающему слою как отдельный факт.

## 3. Generation и ограничение памяти

- Tracker привязан к одному Generation и к одной версии Manifest Registry.
- Registry/sample Generation проверяется до изменения cursor.
- При новой Generation создаётся новый tracker вместе с новым registry; cursors не переносятся через deployment activation.
- Число cursors ограничено количеством point bindings активного Manifest. Неизвестные points отвергаются Registry до добавления в map.
- Нет неограниченного event history, retry queue или таймеров.

## 4. Реализация DEV348H

Добавлен point_sequence_tracker.rs:
- bounded BTreeMap point_id → last accepted point_sequence;
- проверка Generation и Manifest binding;
- применение точного SequenceSemantics из Point Class;
- gap_count и confirmed_loss в результате;
- duplicate/out-of-order rejection без cursor mutation;
- Generation-scoped construction.

Unit tests проверяют произвольный первый sequence, MonotonicOnly numeric gap, ContiguousExpected confirmed gap, cursor advancement after gap, duplicate/out-of-order, registry fencing и tracker/registry Generation mismatch.

## 5. Важные ограничения

Tracker пока не:
- сохраняет cursor на диск и не восстанавливает его после restart;
- принимает durable ACK/WAL/replay receipt;
- связывает gap с QualityReason или EffectiveQuality;
- создаёт CommLost/Bad/Uncertain сам по себе;
- выполняет protocol-specific sequence mapping;
- проверяет native source sequence;
- реализует multi-worker ownership/failover transfer;
- интегрирован в существующий production ingress/Point Runtime.

Confirmed loss — отдельный диагностический факт, не автоматический CommLost. Его влияние на EffectiveQuality должно быть задано отдельной quality policy и применено Runtime atomically.
