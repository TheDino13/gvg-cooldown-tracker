# GvG Cooldown Tracker

Lightweight Windows desktop HUD and click-through overlay for tracking Guild vs Guild (GvG) cooldowns in **Where Winds Meet**, with optional real-time guild sync and Discord voice callouts via [FrostBloom](https://frostbloom.duckdns.org/gvg_tracker).

## Safety & Design Principles

- **Screen pixels only.** Captures frames via Windows Graphics Capture (`windows-capture`), runs Windows native OCR and template matching, and renders a separate click-through overlay window excluded from capture (`WDA_EXCLUDEFROMCAPTURE`).
- **No game injection.** Does not read game memory, hook graphics APIs, inspect network traffic, or send input to the game.
- **Standalone executable.** Single portable `gvg-tracker.exe` with embedded default profile and SHA-256 verified auto-updates from GitHub Releases.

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
