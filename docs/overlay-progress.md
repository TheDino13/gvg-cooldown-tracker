# GvG overlay — текущий прогресс (WIP)

## Статус прямо сейчас

- Ветка: `main`, исходный коммит: `75aa4fd`.
- **Это незавершённый refactor, а не готовый новый overlay.**
- Подключённая сейчас часть проходит `cargo check`.
- Полный прогон перед сохранением: **46 тестов passed, 0 failed**.
- Есть предупреждения `dead_code` для новых, пока неиспользуемых monitor/DPI-хелперов и старое предупреждение про unused dependency `windows-capture`.
- Старый `client/src/gui/widget.rs` ещё подключён и остаётся активным виджетом. Новый overlay-процесс ещё не включён в приложение.

## Что уже сделано и проверено

### Предыдущая работа над виджетом

- Отдельный egui/vviewport, frameless/always-on-top/click-through и `WDA_EXCLUDEFROMCAPTURE`.
- Отложенное применение resize на mouse-up вместо непрерывного `InnerSize`.
- Автоматические сценарии resize и сохранения геометрии проходили; ручной быстрый сценарий до новой задачи не был подтверждён как окончательно исправленный.
- Поиск причин SIGSEGV: upstream report’ы [egui #4061](https://github.com/emilk/egui/issues/4061) и [#5460](https://github.com/emilk/egui/issues/5460). Готового upstream-фикса нет.
- Проверен важный архитектурный факт: **winit EventLoop нельзя создать повторно в том же процессе**, даже в другом потоке (`EventLoop can't be recreated`).

### Новая модель компактного overlay

- В `TriggerDef` добавлены опциональные поля:
  - `short_label`;
  - `icon`;
  - `category`;
  - `long_cooldown`;
  - `show_last_s` (для долгого кулдауна по умолчанию 10 секунд);
  - `toast` (по умолчанию `true`).
- В `Layout` добавлен личный `OverlayLayout`:
  - `enabled = false` по умолчанию;
  - `edit_hotkey = "ctrl+alt+w"`;
  - независимые normalized rect’ы `chips` и `toasts`.
- Дефолты:
  - чипы: `x=0.015, y=0.29, w=0.20, h=0.21`;
  - тосты: `x=0.72, y=0.54, w=0.25, h=0.18`, правый край `0.97` (отступ 3%).
- `OverlayModel` уже реализует:
  - только активные таймеры с `timer_s`;
  - скрытие готовых таймеров;
  - долгие кулдауны только в последние N секунд;
  - сортировку по оставшемуся времени и maksimum 5 самых коротких чипов;
  - тосты на 2.5 секунды, maksimum 3;
  - `toast = false` для событий, которые не нужно дублировать.
- `profiles/example/pack.toml` заполнен короткими labels, категориями, иконкой городской защиты, `show_last_s = 10` и `toast = false` для `boss_spawn`.
- `profiles/example/layout.toml` получил личную секцию `[overlay]` с normalized геометрией.
- В `native.rs` добавлены monitor/DPI-хелперы и `LWA_COLORKEY | LWA_ALPHA`; они компилируются, но пока не используются новым UI.

## Написано, но ещё НЕ подключено и НЕ проверено сборкой

- `client/src/gui/overlay/ipc.rs` — родительский процесс и JSON-lines IPC через stdin/stdout.
- `client/src/gui/overlay/child.rs` — черновик отдельного UI-процесса:
  - root-окно для чипов;
  - отдельный immediate viewport для тостов;
  - независимые normalized rect’ы;
  - масштаб от высоты монитора;
  - кэш иконок и fallback-код категории;
  - edit mode с drag и отложенным resize.
- В `client/src/gui/overlay/mod.rs` сейчас объявлен только `model`; **`ipc` и `child` ещё не добавлены туда и поэтому не компилировались**. В них могут быть ошибки.
- В `main.rs` ещё нет флага `--overlay-child`.
- `gui/mod.rs` ещё использует старый `WidgetState`, а не `OverlayProcess`/`OverlayHandle`.
- `WidgetConfig` ещё содержит старую геометрию/enabled/hotkey; перенос этих настроек полностью в `layout.toml` не завершён.

## Что делать дальше — по порядку

1. **Скомпилировать новый код по частям.** Добавить `pub mod ipc; pub mod child;` в `overlay/mod.rs`, исправить ошибки, не включая новый UI в production-путь.
2. **Добавить `--overlay-child` в `main.rs`.** Ветка должна запускаться до загрузки `ClientConfig`, Profile, runtime, capture и сетевого клиента. Логи — только в stderr; stdout зарезервирован для JSON-lines IPC.
3. **Заменить старый viewport в `gui/mod.rs` на `OverlayProcess`.** Главный процесс шлёт `OverlaySnapshot`, `SetEnabled`, `SetEditing`, `ReplaceLayout` и `Shutdown`; дочерний возвращает `LayoutChanged` и `Error`.
4. **Подключить `OverlayModel` к `TrackerApp::pump`.** На каждое событие вызывать `on_event`, а каждый GUI tick публиковать `snapshot(&timers, &profile, now)` в shared snapshot для writer-потока.
5. **Завершить перенос настроек.** Оставить в `WidgetConfig` только `renderer`, `main_x`, `main_y`; `enabled`, `edit_hotkey`, `chips` и `toasts` хранить только в личном `layout.toml`. Обновить examples/docs и решить, нужна ли миграция старого `widget.toml`.
6. **Сохранять изменения геометрии в главном процессе.** На `LayoutChanged` обновлять `profile.layout.overlay` и вызывать `profile.save_layout()`; не позволить дочернему процессу самостоятельно перезаписывать zones.
7. **Проверить дочерний процесс отдельно на временном профиле:** manual buttons/hotkeys, чипы и тосты, независимые позиции, полупрозрачность, affinity, click-through, hotkey edit mode, resize только на mouse-up и сохранение после перезапуска.
8. **Приёмочная проверка:** скриншоты на 1920×1080 и 1385×786, replay без overlay в кадрах, отсутствие изменений детекции/протокола/сервера. Только после этого обновить README и считать задачу завершённой.

## Архитектурные решения и риски

- Выбраны **два процесса одного exe**, потому что второй winit EventLoop в том же процессе создать нельзя, а cross-monitor multi-viewport ранее зависал.
- IPC — только локальный JSON-lines через stdin/stdout дочернего процесса. Это не инжект в игру и не изменение серверного протокола.
- Resize по-прежнему должен применяться **только на mouse-up**; непрерывный `InnerSize` и нативный `BeginResize` оба приводили к SIGSEGV на этой машине.
- В рабочем дереве также есть ранее начатые изменения NCC/шаблонов. Они не относятся к overlay; при продолжении нельзя случайно изменить их поведение или смешать unrelated-правки с проверками overlay.
