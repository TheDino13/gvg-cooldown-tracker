# GvG overlay — статус интеграции

## Текущий статус

- Новый компактный overlay подключён к главному GUI. Старый same-process `client/src/gui/widget.rs` удалён.
- Используются два процесса одного exe: главный GUI/detection и UI-only `--overlay-child`.
- Дочерняя ветка запускается до загрузки `ClientConfig`, `Profile`, runtime, capture и сетевого клиента. Логи идут в stderr, stdout зарезервирован для JSON-lines IPC.
- Главный процесс отправляет `OverlaySnapshot`, `SetEnabled`, `SetEditing`, `ReplaceLayout` и `Shutdown`; дочерний возвращает `LayoutChanged` и `Error`.
- При закрытии главного окна дочерний процесс получает `Shutdown`; после трёх секунд ожидания родитель завершает его принудительно и дожидается IPC-потоков.
- `OverlayModel` получает каждое событие в `TrackerApp::pump`; актуальный snapshot публикуется на каждом GUI tick. Writer отправляет только последний непрочитанный snapshot.
- Чипы и тосты имеют независимые normalized rect’ы, drag и resize. Resize применяется после mouse-up; содержимое прокручивается на маленьких экранах.
- `WidgetConfig` содержит только `renderer`, `main_x` и `main_y`. `enabled`, `edit_hotkey`, `chips` и `toasts` хранятся в `[overlay]` личного `layout.toml`.
- Если секции `[overlay]` ещё нет, старый `widget.toml` мигрируется один раз: enabled/hotkey и старый прямоугольник переносятся в chips, toasts получают defaults. Существующий `[overlay]` и zones не перезаписываются миграцией.
- `LayoutChanged` обрабатывается только главным процессом: он обновляет `profile.layout.overlay` и вызывает `profile.save_layout()`. Дочерний процесс не пишет профиль.

## Автоматическая проверка

В Linux sandbox выполнено:

- `cargo check --all-targets` — успешно, без предупреждений.
- `cargo check --all-targets --no-default-features` — успешно, без предупреждений.
- `cargo clippy --all-targets -- -D warnings` — успешно.
- `cargo clippy --all-targets --no-default-features -- -D warnings` — успешно.
- `cargo build` — успешно.
- `cargo test` — **54 passed, 0 failed, 2 ignored**: 50 unit-тестов, 1 dataset-тест и 3 быстрых synthetic-теста.
- `cargo test --no-default-features` — **33 passed, 0 failed, 2 ignored**: 29 unit-тестов, 1 dataset-тест и 3 быстрых synthetic-теста.

Новые тесты покрывают JSON-lines roundtrip, normalized-геометрию на 1920×1080 и 1385×786, click-through/edit mode, независимые rect’ы чипов и тостов, resize только после release, миграцию legacy-настроек и сохранение zones.

`GVG_DATASET` не задан, поэтому dataset-тест завершился без прогона реальных записей. Долгие `detection_speed` и `standard_scenario_matrix` остались ignored и не запускались. Глобальный `cargo fmt` не применялся, чтобы не смешивать refactor с массовым reformat; изменённые overlay-файлы форматировались точечно.

## Остался ручной acceptance на Windows

На временном профиле нужно проверить:

1. Ручные кнопки и горячие клавиши, появление чипов и тостов, скрытие готовых таймеров и долгих кулдаунов вне `show_last_s`.
2. Независимые позиции чипов и тостов, drag, resize только на mouse-up и сохранение обоих rect’ов после перезапуска.
3. Полупрозрачность, frameless/always-on-top, click-through вне edit mode, работу горячей клавиши edit mode и возврат фокуса главному окну.
4. `WDA_EXCLUDEFROMCAPTURE` на обоих HWND и отсутствие overlay в replay/записи WGC.
5. Скриншоты на 1920×1080 и 1385×786, работу на втором мониторе и после смены DPI.
6. Корректное завершение дочернего процесса при выходе из главного окна и отсутствие осиротевшего `gvg-tracker.exe --overlay-child`.

Эти сценарии в Linux sandbox не выполнялись. Детекция, сетевой протокол и server не изменялись.

## Архитектурные ограничения

- IPC — только локальный JSON-lines через stdin/stdout дочернего процесса.
- Resize применяется только на mouse-up: непрерывный `InnerSize` и нативный `BeginResize` ранее приводили к SIGSEGV.
- Второй winit `EventLoop` в том же процессе создать нельзя, поэтому UI вынесен в отдельный процесс того же exe.
- Никакого инжекта, хуков в игру, чтения её памяти или рисования через графический API игры.
