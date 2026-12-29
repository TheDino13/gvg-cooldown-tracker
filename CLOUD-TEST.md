# GvG Tracker — проверка видео в Cloud session

## Что нужно из репозитория

- Текущий `main` с UI, триггерами и presence Goose/Bulwark.
- `client/examples/presence_report.rs` — CSV-отчёт presence для каждого кадра.
- `tools/video-test.sh` — извлечение кадров и три проверки одной командой.
- `PROMPT.md` — готовый prompt для Cloud session.

Контрольные PNG из `data/` намеренно не хранятся в git. Видео-прогон и `presence_report` работают без них. Тесты, которым нужны именно эти reference PNG, печатают `skip` и завершаются без ошибки, если `data/` отсутствует.

## Требования

- Stable Rust и `cargo`.
- `ffmpeg` в `PATH` (или `FFMPEG=/полный/путь/к/ffmpeg`).
- GUI не нужен: команды используют `--no-default-features`.
- Локальный MP4/MKV или другой формат, который читает ffmpeg. YouTube-ссылку сначала нужно разрешённым способом превратить в локальный файл.

## Быстрый запуск

```bash
git clone https://github.com/TheDino13/gvg-cooldown-tracker.git
cd gvg-cooldown-tracker
chmod +x tools/video-test.sh
./tools/video-test.sh /path/to/video.mp4 /tmp/gvg-output 5
```

Третий аргумент — FPS нарезки. Для быстрых переходов HUD можно использовать `10`. Масштабирование кадра не выполняется.

Для длинного видео:

```bash
RELEASE=1 ./tools/video-test.sh /path/to/video.mp4 /tmp/gvg-output 5
```

Если программы лежат не в `PATH`:

```bash
FFMPEG=/opt/ffmpeg/bin/ffmpeg CARGO=$HOME/.cargo/bin/cargo \
  ./tools/video-test.sh /path/to/video.mp4 /tmp/gvg-output 5
```

Скрипт использует `ffmpeg -n` и не перезаписывает существующие PNG. Для повторного прогона укажи новую output-папку.

## Результат

| Файл | Что содержит |
|---|---|
| `frames/` | PNG-кадры в исходном разрешении |
| `presence.csv` | Независимая оценка Goose/Bulwark на каждом кадре |
| `trigger-scores.txt` | Уверенность каждого шаблона на каждом кадре, без debounce/lockout |
| `replay.txt` | События после debounce/lockout и сравнение с `expected.toml`, если он есть |

### Колонки `presence.csv`

- `time_s` — номер кадра / FPS; первый кадр имеет время `0`.
- `status=ok` — сторона и объекты оценены; `unknown` — кадр слишком мал или цвет сторон неоднозначен.
- `side` — выбранная красная сторона HUD: `left` или `right`.
- `goose=1` — найден именно красный гусь. Синий гусь не считается.
- `bulwark=1` — хотя бы одна из трёх красных башен заполнена. Три пустые башни дают `0`.
- `goose_score`, `goose_red_frac` — качество и цвет совпадения гуся.
- `tower_scores`, `tower_red_fracs` — три значения через `;` для контура и заливки башен.

**`goose=1` или `bulwark=1` означает наличие объекта в HUD, а не срабатывание триггера.** Само событие и его время смотри в `replay.txt`.

Offline-отчёт оценивает каждый кадр независимо. Он не симулирует таймеры и скрытие готовых/активных overlay-чипов; для этой части нужен local Windows GUI с `--replay --live`.

## Ручной запуск без скрипта

```bash
mkdir -p /tmp/gvg-frames
ffmpeg -i /path/to/video.mp4 -vf fps=5 /tmp/gvg-frames/%06d.png

cd client
cargo run --no-default-features --example presence_report -- \
  /tmp/gvg-frames 5 > /tmp/presence.csv

cargo run --no-default-features -- \
  --profile profiles/example --score /tmp/gvg-frames \
  > /tmp/trigger-scores.txt

cargo run --no-default-features -- \
  --profile profiles/example --replay /tmp/gvg-frames --fps 5 \
  > /tmp/replay.txt
```

## Разметка ожидаемых событий

Чтобы replay автоматически посчитал пропуски и ложные срабатывания, положи `expected.toml` рядом с PNG:

```toml
[[event]]
trigger = "hair_pulling"
at_s = 12.4

[[event]]
trigger = "you_got_a_problem"
at_s = 25.0

[[event]]
trigger = "enemyDesperateSurge"
at_s = 40.0

[[event]]
trigger = "boss_spawn"
at_s = 55.0
```

Время — секунда первого появления события от начала нарезки. Совпадение засчитывается в окне ±2 секунды. Без разметки replay печатает только фактические события; пропуски нужно сверять с видео вручную.

## Проверка кода

```bash
cd client
cargo test --no-default-features
```

В чистом clone тесты с reference PNG из `data/` пропускаются. Сами детекторы, pipeline, synthetic-тесты и видео-инструменты запускаются без дополнительных файлов.

## Ограничения

- Windows Graphics Capture и local Windows overlay в Cloud не проверяются.
- Текущие пороги и ROI калиброваны по кадрам 1919×1079 и 2086×1179. Новое видео может показать другую масштабируемость HUD — это и есть цель прогона.
- Не коммить и не пушить дополнительные изменения без отдельного запроса владельца репозитория.
