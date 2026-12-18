# GvG overlay — прогресс и следующие шаги (WIP)

## Статус

- Локальный WIP `c245e88` объединён с `origin/main` (`c287ad6`, `70f0fa2`, `a4778a9`). Конфликты разрешены без потери локального overlay или удалённых изменений dataset/synthetic/detection.
- **Это незавершённый refactor, а не готовый новый overlay.** Старый `client/src/gui/widget.rs` остаётся активным виджетом.
- `cargo check --all-targets`: успешно.
- `cargo test`: **52 passed, 0 failed, 2 ignored** — 48 unit-тестов, 1 dataset-тест и 3 быстрых синтетических теста. Два долгих синтетических сценария пропущены по `--ignored`.
- `cargo test --no-default-features`: **33 passed, 0 failed, 2 ignored** — 29 unit-тестов, 1 dataset-тест и 3 быстрых синтетических теста.
- Реальные записи dataset не запускались: `GVG_DATASET` не задан, поэтому dataset-тест завершается без прогона записей.
- `cargo fmt -- --check` сообщает о форматировании в старых и удалённых файлах. Глобальный `cargo fmt` не применялся, чтобы не смешивать merge с массовым reformat.
- Остаются шесть `dead_code`-предупреждений для пока неиспользуемых monitor/DPI-хелперов и старое предупреждение `unused dependency windows-capture`.

## Что сохранено при merge

- Сохранены удалённые `Matcher` и `Method`, ZNCC, pyramid search, проверка полос, dataset/CLI (`--score`, `--fit-scale`), synthetic/e2e и изменения сервера.
- Локальный эксперимент `client/examples/ncc_risk.rs`: в новый `ncc.rs` добавлены совместимые `best_match_raw` и `best_match_zero_mean`, а также проверка сырой NCC на плоской зоне.
- Удалённые CLI-режимы `--live` и `--headless` и локальную загрузку `WidgetConfig`. Оба GUI-пути теперь передают widget config в `run_ui`; headless не требует `widget.toml`.
- Боевой пак остался в `client/profiles/example/pack.toml`. Удалённый пак для генерируемых эталонов вынесен в `client/profiles/synthetic/pack.toml`; `tests/support/harness.rs` использует именно его. Так два разных `boss_spawn` не конфликтуют.
- Auto-merged `Cargo.toml`, `Cargo.lock` и `config/layout.rs` проверены общей сборкой и тестами.

## Overlay: сделано и проверено

### Предыдущая работа над виджетом

- Отдельный egui viewport, frameless/always-on-top/click-through и `WDA_EXCLUDEFROMCAPTURE`.
- Отложенное применение resize на mouse-up вместо непрерывного `InnerSize`.
- Автоматические сценарии resize и сохранения геометрии проходили. Ручной быстрый сценарий до новой задачи не подтверждён как окончательно исправленный.
- Причины SIGSEGV искались в upstream-report’ах [egui #4061](https://github.com/emilk/egui/issues/4061) и [#5460](https://github.com/emilk/egui/issues/5460). Готового upstream-фикса нет.
- Проверено: **winit EventLoop нельзя создать повторно в том же процессе**, даже в другом потоке (`EventLoop can't be recreated`).

### Модель компактного overlay

- В `TriggerDef` добавлены `short_label`, `icon`, `category`, `long_cooldown`, `show_last_s` и `toast`. Для долгого кулдауна `show_last_s` по умолчанию равен 10 секундам, для тоста — `true`.
- В `Layout` добавлен личный `OverlayLayout`: `enabled = false`, `edit_hotkey = "ctrl+alt+w"` и независимые normalized rect’ы `chips` и `toasts`.
- Дефолты: чипы `x=0.015, y=0.29, w=0.20, h=0.21`; тосты `x=0.72, y=0.54, w=0.25, h=0.18`, правый край `0.97`.
- `OverlayModel` реализует только активные таймеры, скрытие готовых, долгие кулдауны в последние N секунд, максимум пять самых коротких чипов, тосты на 2.5 секунды и максимум три тоста. Пять тестов модели проходят.
- `profiles/example/pack.toml` содержит короткие labels, категории, иконку городской защиты, `show_last_s = 10` и `toast = false` для `boss_spawn`.
- `profiles/example/layout.toml` содержит личную секцию `[overlay]`.
- `native.rs` содержит monitor/DPI-хелперы и `LWA_COLORKEY | LWA_ALPHA`; они компилируются, но новый UI их ещё не использует.

## Написано, но не подключено и не проверено сборкой

- `client/src/gui/overlay/ipc.rs` — родительский процесс и JSON-lines IPC через stdin/stdout.
- `client/src/gui/overlay/child.rs` — черновик отдельного UI-процесса: root-окно чипов, immediate viewport тостов, normalized rect’ы, масштаб от высоты монитора, кэш иконок, edit mode с drag и отложенным resize.
- В `client/src/gui/overlay/mod.rs` объявлен только `model`. Файлы `ipc` и `child` поэтому **ещё не компилировались** и могут содержать ошибки.
- В `main.rs` нет флага `--overlay-child`.
- `gui/mod.rs` использует старый `WidgetState`, а не `OverlayProcess`/`OverlayHandle`.
- `WidgetConfig` ещё содержит старую геометрию, `enabled` и hotkey. Перенос этих настроек в `layout.toml` не завершён.

## Следующие шаги

1. Добавить `pub mod ipc; pub mod child;` в `overlay/mod.rs` и исправить ошибки компиляции, не включая новый UI в production-путь.
2. Добавить `--overlay-child` в `main.rs`. Запускать эту ветку до загрузки `ClientConfig`, Profile, runtime, capture и сетевого клиента. Направлять логи только в stderr, а stdout оставить для JSON-lines IPC.
3. Заменить старый viewport в `gui/mod.rs` на `OverlayProcess`. Главный процесс должен отправлять `OverlaySnapshot`, `SetEnabled`, `SetEditing`, `ReplaceLayout` и `Shutdown`; дочерний — возвращать `LayoutChanged` и `Error`.
4. Подключить `OverlayModel` к `TrackerApp::pump`: вызывать `on_event` для каждого события и публиковать `snapshot(&timers, &profile, now)` на каждом GUI tick.
5. Завершить перенос настроек. Оставить в `WidgetConfig` только `renderer`, `main_x`, `main_y`; `enabled`, `edit_hotkey`, `chips` и `toasts` хранить в личном `layout.toml`. Отдельно решить миграцию старого `widget.toml`.
6. Сохранять геометрию в главном процессе: на `LayoutChanged` обновлять `profile.layout.overlay` и вызывать `profile.save_layout()`. Дочерний процесс не должен перезаписывать zones.
7. Проверить дочерний процесс на временном профиле: manual buttons/hotkeys, чипы и тосты, независимые позиции, полупрозрачность, affinity, click-through, hotkey edit mode, resize только на mouse-up и сохранение после перезапуска.
8. Провести приёмку: скриншоты на 1920×1080 и 1385×786, replay без overlay в кадрах, click-through и сохранение позиций. Новый overlay не должен менять детекцию, протокол и сервер; удалённые изменения этих областей сохранены как независимая линия merge.

## Архитектурные решения и ограничения

- Выбраны **два процесса одного exe**: главный GUI/detection и UI-only `--overlay-child`. Второй winit EventLoop в том же процессе создать нельзя, а cross-monitor multi-viewport ранее зависал.
- IPC — только локальный JSON-lines через stdin/stdout дочернего процесса. Это не инжект в игру и не изменение серверного протокола.
- Resize применяется **только на mouse-up**. Непрерывный `InnerSize` и нативный `BeginResize` приводили к SIGSEGV на этой машине.
- Никакого инжекта, хуков в игру, чтения её памяти или рисования через графический API игры.
