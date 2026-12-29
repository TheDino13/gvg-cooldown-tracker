# GvG Cooldown Tracker

Lightweight Windows desktop HUD and click-through overlay for tracking Guild vs Guild (GvG) cooldowns in **Where Winds Meet**, with optional real-time guild sync and Discord voice callouts via [FrostBloom](https://frostbloom.duckdns.org/gvg_tracker).

## Performance & Resource Usage

Measured on Windows 11 (16-thread CPU) running the standalone release binary at the default 150 ms (~6.7 FPS) capture interval:

| Metric | Value | Notes |
|---|---|---|
| Executable size | **8.0 MB** | Single portable `.exe`, no installer or runtime needed |
| Main process RAM | **~125–135 MB** | Working Set (GUI + Windows Graphics Capture + OCR + ZNCC) |
| Overlay process RAM | **~65 MB** | Working Set (separate UI-only `--overlay-child` process) |
| Total RAM | **~190–200 MB** | With default `glow` OpenGL renderer |
| CPU usage | **~5–6% main / < 0.5% overlay** | Adjustable capture interval (`50–500 ms` in Settings) |
| Detection latency | **~300–450 ms** | 2 consecutive matching frames at 150 ms to avoid false positives; hotkeys fire immediately |
| Network bandwidth | **< 1 KB / event** | Persistent `wss://` sends small JSON events only; zero frames or screenshots are uploaded |

## Security & Privacy

- **Read-only screen capture (no injection):** Uses the standard Windows Graphics Capture API (`windows-capture`). Never reads game memory, hooks graphics APIs (DirectX/Vulkan), injects DLLs, or sends simulated input to the game.
- **Process isolation:** The click-through overlay runs in a separate UI-only child process (`--overlay-child`) communicating over local stdin/stdout JSON lines. It never loads `client.toml`, auth tokens, capture code, or network clients.
- **Capture-safe overlay:** Marks overlay windows with `WDA_EXCLUDEFROMCAPTURE` and uses click-through layered windows (`LWA_COLORKEY | LWA_ALPHA`).
- **Transport & token hygiene:** Enforces encrypted `wss://` / `https://` for remote servers. Tokens are sent only in the first WebSocket `auth` frame or `Authorization: Bearer` header (never in query strings), redacted in debug logs, and scoped strictly to tracker endpoints on FrostBloom.
- **Verified self-updates:** Checks GitHub Releases over HTTPS against a strict GitHub host allowlist, verifies the downloaded binary's SHA-256 hash against `SHA256SUMS.txt` and Windows PE (`MZ`) header, and swaps the executable atomically with rollback on failure.
- **Offline-first & zero telemetry:** No analytics, crash uploads, or background tracking. Works completely offline in local mode without a server or token.

## Download & Quick Start

Download the latest `gvg-tracker.exe` from the [FrostBloom GvG Tracker page](https://frostbloom.duckdns.org/gvg_tracker) or [GitHub Releases](https://github.com/TheDino13/gvg-cooldown-tracker/releases/latest).

1. **Save & run:** Put `gvg-tracker.exe` in any folder and open it. On first launch it automatically creates `client.toml` and extracts the default trigger profile.
2. **Enable overlay:** Run the game in **Borderless Window**, check **Compact Overlay**, and press `Ctrl+Alt+W` to move or resize the overlay chips and toasts.
3. **Optional guild sync:** Open **Settings**, enter your **Guild ID** and **Tracker Token** from your guild officer, and click **Save Settings** to sync timers and voice alerts across officers.

## Tracked GvG Skills & Default Hotkeys

| Trigger | Side | Effect | Cooldown | Hotkey |
|---|---|---:|---:|---|
| City Protection | Ally | 20s | 3:00 | `Ctrl+Alt+1` |
| City Protection | Enemy | 20s | 3:00 | Auto (buff icon + curtain) |
| Desperate Surge | Ally | 15s | 2:00 | `Ctrl+Alt+3` |
| Desperate Surge | Enemy | 15s | 2:00 | Auto (red banner OCR) |
| Goose Double Damage | Enemy | 10s | 1:30 | `Ctrl+Alt+4` |
| Bulwark Double Damage | Enemy | 10s | 1:30 | `Ctrl+Alt+5` |
| Zeal / Morale | Ally | — | — | `Ctrl+Alt+2` |
| Boss Spawn | Boss | — | — | `Ctrl+Alt+B` |

- Click any card in the main window to manually fire a timer, or click the reset icon on an active card to clear a false positive locally.
- Double Damage overlay chips automatically hide/show based on Goose and Bulwark HUD presence detection.
- `Ctrl+Alt+W` toggles overlay position/size editing (use arrow keys to nudge by 8 px, `Shift+Arrows` to resize, `Ctrl` for 1 px precision).

## Repository Layout

```text
client/                         Rust desktop client (egui + windows-capture + Windows.Media.Ocr)
  src/capture/                  Windows Graphics Capture (monitor/window) and frame-folder replay
  src/config/                   client.toml, pack.toml, layout.toml, widget.toml, embedded defaults, .gvgpack
  src/detect/                   Windows native OCR, ZNCC template matching, curtain progress, HUD presence
  src/gui/                      2-column Tactical HUD, custom vector icons, calibration tab, overlay child process
  src/net/                      WebSocket client (auth-first, backoff) and guild pack sync
  src/updater.rs                HTTPS GitHub Releases self-updater with SHA-256 verification and atomic swap
  profiles/example/             Default v2 trigger pack, layout, and templates (embedded into the exe)
  profiles/synthetic/           Synthetic HUD pack for automated tests
server/                         Reference FastAPI + Redis tracker module for FrostBloom
  frostbloom_tracker/           /ws/tracker/{guild_id}, /api/tracker/{guild_id}/pack, Redis dedup, fan-out
tools/
  package-release.ps1           Local single-file release builder (dist/gvg-tracker.exe + SHA256SUMS.txt)
  video-test.sh                 Offline ffmpeg video evaluation (presence + trigger scores + replay)
.github/workflows/
  client.yml                    CI checks (clippy + GUI & headless tests + release build)
  release.yml                   Automated Windows GitHub Releases publisher on v* tags
```

## Building & Testing from Source

### Prerequisites
- **Windows 10/11** with Rust stable (`rustup`), either MSVC or GNU (`x86_64-pc-windows-gnu` with MinGW).
- **Python 3.11+** (only needed for the optional `server/` test suite).

### Client (Rust)

```powershell
cd client
cargo clippy --all-targets -- -D warnings
cargo clippy --no-default-features --all-targets -- -D warnings
cargo test --lib
cargo test --no-default-features --lib
```

Run in preview mode (no capture or network required):

```powershell
cargo run -- --preview
```

Build the standalone release executable (`dist/gvg-tracker.exe` + `dist/SHA256SUMS.txt`):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\package-release.ps1
```

### Server Module (Python)

```powershell
cd server
pip install -e ".[test]"
pytest
```

## Offline Video Testing & Synthetic Replay

Reference screenshots and recordings in `data/` are intentionally excluded from git. Tests that depend on local reference files skip cleanly on a fresh clone.

To test detection against a local recording (`ffmpeg` required):

```bash
./tools/video-test.sh /path/to/recording.mp4 /tmp/gvg-output 5
```

Synthetic HUD tests run without external footage:

```bash
cd client
cargo test --no-default-features --test synthetic -- --nocapture
```

## License

MIT License. See [LICENSE](LICENSE).
