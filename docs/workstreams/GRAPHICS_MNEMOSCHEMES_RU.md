# Рабочее направление: графика и мнемосхемы

## Цель
Создать AVIC graphics/PX-подсистему для инженерного построения, хранения, отображения и обслуживания мнемосхем, связав визуальные элементы с canonical engineering model и Point/Signal Runtime.

## Область работ
- Graphics primitives: геометрия, линии, заливки, текст, группы, слои, трансформации.
- Widget/component model: свойства, типы, defaults, bindings, события, навигация.
- Документ мнемосхемы: стабильный формат, версии, импорт/экспорт и validation.
- Редактор: canvas, selection, resize/rotate, alignment, layers, property inspector.
- Runtime renderer для опубликованных страниц; подписка на значения/качество/состояния точек.
- SVG/HVAC library: AHU, dampers, filters, coils, fans, pumps, valves, ducts и пользовательские шаблоны.
- Drag/drop точек из дерева на графические элементы; безопасная запись команд только через Rust command path.

## Не входит
- FBD compiler/Scheduler.
- Protocol drivers и прямой BACnet/Modbus I/O.
- Общий HTML Workbench shell и его дерево (ветка workbench), кроме согласованных интерфейсов встраивания.
- Python и исполнение инженерной логики в браузере.

## Архитектурные владельцы
Rust владеет document model, validation, bindings contract, artifact build и command authorization. HTML5/JavaScript — редактор и renderer. Runtime data/commands идут через утверждённые API Rust.

## Последовательность
1. Изучить текущие AVIC page/binding/artifact модели и не заводить второй источник истины.
2. Определить формат документа и версионирование.
3. Реализовать primitives и widget contract.
4. Реализовать редактор и property inspector.
5. Реализовать runtime rendering, live bindings и HVAC templates.
6. Добавить round-trip, rendering и permission tests.

## Критерии готовности
- Документ сохраняется/загружается без потери свойств.
- Binding показывает value, status/quality и timestamp; stale/bad состояния видимы.
- Запись проходит только через Rust command ownership/authorization.
- Editor и published runtime используют одну модель документа.
- Linux/Windows CI и architecture gate зелёные на точном SHA.

## Источники
- docs/NIAGARA5_DERIVED_AVIC_ARCHITECTURE_RU.md
- docs/NIAGARA_MODULE_EVIDENCE_REGISTER_RU.md
- Niagara evidence: gx-rt/ux/wb, pxEditor-wb, hx-wb, template-rt/wb, entityIo-rt.
- hx-rt и chart-ux не предоставлены; не считать их обязательными источниками.
