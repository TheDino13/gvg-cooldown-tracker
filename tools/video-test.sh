#!/usr/bin/env sh
# Извлечь PNG из видео и прогнать presence, scores и replay.
# Usage: tools/video-test.sh VIDEO.mp4 [OUTPUT_DIR] [FPS]
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 3 ]; then
    echo "usage: $0 VIDEO.mp4 [OUTPUT_DIR] [FPS]" >&2
    exit 2
fi

VIDEO=$1
OUT=${2:-"video-test-output-$(date +%Y%m%d-%H%M%S)"}
FPS=${3:-5}
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
FFMPEG=${FFMPEG:-ffmpeg}
CARGO=${CARGO:-cargo}

if ! command -v "$FFMPEG" >/dev/null 2>&1; then
    echo "ffmpeg не найден. Установи ffmpeg или задай FFMPEG=/полный/путь/к/ffmpeg" >&2
    exit 2
fi
if ! command -v "$CARGO" >/dev/null 2>&1; then
    echo "cargo не найден. Установи stable Rust или задай CARGO=/полный/путь/к/cargo" >&2
    exit 2
fi

mkdir -p "$OUT"
OUT=$(CDPATH= cd -- "$OUT" && pwd)
mkdir -p "$OUT/frames"

# -n: не перезаписывать существующие кадры. Масштабирование не выполняется.
"$FFMPEG" -hide_banner -loglevel warning -n -i "$VIDEO" \
    -vf "fps=$FPS" "$OUT/frames/%06d.png"

PROFILE_ARGS="--no-default-features"
if [ "${RELEASE:-0}" = "1" ]; then
    PROFILE_ARGS="$PROFILE_ARGS --release"
fi

cd "$ROOT/client"

# Presence считается отдельно: обычный replay его не вызывает.
# shellcheck disable=SC2086
"$CARGO" run $PROFILE_ARGS --example presence_report -- \
    "$OUT/frames" "$FPS" > "$OUT/presence.csv"

# Уверенность каждого шаблона на каждом кадре, без debounce/lockout.
# shellcheck disable=SC2086
"$CARGO" run $PROFILE_ARGS -- \
    --profile profiles/example --score "$OUT/frames" \
    > "$OUT/trigger-scores.txt"

# События после debounce/lockout. Если рядом с frames лежит expected.toml,
# replay также посчитает missed/false positives и может вернуть exit 1.
if "$CARGO" run $PROFILE_ARGS -- \
    --profile profiles/example --replay "$OUT/frames" --fps "$FPS" \
    > "$OUT/replay.txt"; then
    REPLAY_STATUS=0
else
    REPLAY_STATUS=$?
fi

printf '\nГотово. Отчёты:\n  %s\n  %s\n  %s\n' \
    "$OUT/presence.csv" "$OUT/trigger-scores.txt" "$OUT/replay.txt"
printf 'Кадры: %s\nReplay exit: %s (1 возможен при missed/false positives)\n' \
    "$OUT/frames" "$REPLAY_STATUS"
