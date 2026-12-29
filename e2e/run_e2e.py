"""End-to-end run without the game: three officers' trackers replay synthetic GvG footage in
real time against the real FrostBloom web app on localhost.

    FROSTBLOOM_DIR=../discord_bot python e2e/run_e2e.py [--seconds 120] [--keep]

Checks that:
- each client detects every labelled event on its own screen (1440p, 1080p, and a late joiner);
- the server accepts each event once per guild and rejects the other officers' copies as duplicates;
- voice lines are queued only for triggers with "voice";
- every accepted event reaches the other trackers as a remote event.

Needs: cargo, python with the bot's requirements, optionally redis-server (otherwise the
server's in-process lockout is used).
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CLIENT = ROOT / "client"
ap = argparse.ArgumentParser()
ap.add_argument("--seconds", type=float, default=120)
ap.add_argument("--out", default=str(ROOT / "target-e2e"))
ap.add_argument("--keep", action="store_true", help="reuse frames from a previous run")
ap.add_argument("--no-redis", action="store_true")
ap.add_argument("--analyze-only", action="store_true", help="only re-read the logs of the last run")
args = ap.parse_args()
OUT = Path(args.out).resolve()
OUT.mkdir(parents=True, exist_ok=True)
GUILD = "123"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def sh(cmd, **kw):
    print("$", " ".join(map(str, cmd)), flush=True)
    subprocess.run(cmd, check=True, **kw)


officers = [("pc-a", "trk-a", "1440", 0.0), ("pc-b", "trk-b", "1080", 0.0), ("pc-c", "trk-c", "1440", 1.5)]
server_log = OUT / "server.jsonl"


def run() -> float:
    """Render footage, start Redis + FrostBloom, replay three officers. Returns the start time."""
    # 1. Build the client and render footage for two screens.
    sh(["cargo", "build", "--release", "--no-default-features", "--quiet"], cwd=CLIENT)
    exe = CLIENT / "target" / "release" / ("gvg-tracker.exe" if os.name == "nt" else "gvg-tracker")
    screens = {"1440": (2560, 1440), "1080": (1920, 1080)}
    for name, (w, h) in screens.items():
        if args.keep and (OUT / name / "frames" / "expected.toml").exists():
            continue
        shutil.rmtree(OUT / name, ignore_errors=True)
        sh(["cargo", "run", "--release", "--quiet", "--example", "synth", "--", str(OUT / name), str(w), str(h), "6", "0", str(args.seconds)], cwd=CLIENT)

    # 2. Redis (optional) and the server.
    procs: list[subprocess.Popen] = []
    env = dict(os.environ)
    if not args.no_redis and shutil.which("redis-server"):
        rport = free_port()
        procs.append(subprocess.Popen(["redis-server", "--port", str(rport), "--save", "", "--appendonly", "no"], stdout=subprocess.DEVNULL))
        env["REDIS_URL"] = f"redis://127.0.0.1:{rport}"
    else:
        env["REDIS_URL"] = "redis://127.0.0.1:1"  # unreachable -> in-process lockout
    port = free_port()
    server_log.unlink(missing_ok=True)
    procs.append(
        subprocess.Popen(
            [sys.executable, str(ROOT / "e2e" / "frostbloom_local.py"), "--pack", str(OUT / "1440" / "profile" / "pack.toml"), "--guild", GUILD, "--port", str(port), "--log", str(server_log)],
            env=env,
        )
    )
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
            break
        except OSError:
            time.sleep(0.2)
    else:
        sys.exit("server did not start")

    # 3. Three officers.
    clients = []
    t_start = time.time()
    for cid, token, screen, delay in officers:
        cfg = OUT / f"{cid}.toml"
        cfg.write_text(
            f'server_url = "ws://127.0.0.1:{port}"\nguild_id = "{GUILD}"\ntoken = "{token}"\nclient_id = "{cid}"\n'
            f'profile_dir = "{(OUT / screen / "profile").as_posix()}"\nframe_interval_ms = 200\n',
            encoding="utf-8",
        )
        out = open(OUT / f"{cid}.jsonl", "w", encoding="utf-8")
        cmd = [str(exe), "--config", str(cfg), "--replay", str(OUT / screen / "frames"), "--live", "--headless", "--fps", "5"]
        time.sleep(delay)
        clients.append((cid, delay, subprocess.Popen(cmd, stdout=out, stderr=subprocess.PIPE, text=True, env={**os.environ, "RUST_LOG": "warn"})))
    for cid, _, p in clients:
        _, err = p.communicate(timeout=args.seconds + 120)
        if err.strip():
            print(f"[{cid} stderr]\n{err.strip()}")
    for p in procs:
        p.terminate()

    (OUT / "run.json").write_text(json.dumps({"t_start": t_start}), encoding="utf-8")
    return t_start


t_start = json.loads((OUT / "run.json").read_text())["t_start"] if args.analyze_only else run()
clients = [(cid, delay, None) for cid, _, _, delay in officers]

# 4. Analysis.
expected = tomllib.loads((OUT / "1440" / "frames" / "expected.toml").read_text(encoding="utf-8"))["event"]
pack = {t["id"]: t for t in tomllib.loads((OUT / "1440" / "profile" / "pack.toml").read_text(encoding="utf-8"))["trigger"]}
srv = [json.loads(line) for line in server_log.read_text(encoding="utf-8").splitlines()]
WINDOW = (-2.5, 3.5)  # seconds around the label, in the client's own timeline
problems: list[str] = []
lines = []


def read(cid):
    return [json.loads(line) for line in (OUT / f"{cid}.jsonl").read_text(encoding="utf-8").splitlines() if line.startswith("{")]


for cid, delay, _ in clients:
    evs = read(cid)
    t0 = t_start + delay
    # Seeing an event = detecting it locally, or getting it from another officer first
    # (which correctly locks this PC's own detector).
    seen = [(e["trigger"], e["observed_at"] - t0, e["kind"]) for e in evs if e["kind"] in ("local", "remote")]
    connected = any(e["kind"] == "server" and e["connected"] for e in evs)
    used, missed = set(), []
    for ex in expected:
        m = [i for i, (t, at, _) in enumerate(seen) if i not in used and t == ex["trigger"] and WINDOW[0] <= at - ex["at_s"] <= WINDOW[1]]
        if m:
            used.update(m)
        else:
            missed.append(f'{ex["trigger"]}@{ex["at_s"]}')
    extra = [f"{t}@{at:.1f}" for i, (t, at, k) in enumerate(seen) if i not in used and k == "local"]
    n_local = sum(1 for _, _, k in seen if k == "local")
    lines.append(f"{cid}: connected={connected}, saw {len(expected) - len(missed)}/{len(expected)} labelled events ({n_local} detected itself), spurious={extra}, missed={missed}")
    if not connected:
        problems.append(f"{cid} never connected")
    if missed or extra:
        problems.append(f"{cid}: missed {missed} spurious {extra}")

accepted = [e for e in srv if e["kind"] == "server_event" and e["outcome"] == "accepted"]
rejected = [e for e in srv if e["kind"] == "server_event" and e["outcome"] != "accepted"]
voice = [e for e in srv if e["kind"] == "voice"]
lines.append(f"server: accepted {len(accepted)}, rejected {len(rejected)} ({sorted({e['outcome'] for e in rejected})}), voice lines {[v['line'] for v in voice]}")
lag = [e["lag_s"] for e in srv if e["kind"] == "server_event"]
if lag:
    lines.append(f"server: event lag (observed -> server) max {max(lag):.3f}s, mean {sum(lag) / len(lag):.3f}s")
by_trigger: dict[str, int] = {}
for e in accepted:
    by_trigger[e["trigger"]] = by_trigger.get(e["trigger"], 0) + 1
exp_by_trigger: dict[str, int] = {}
for e in expected:
    exp_by_trigger[e["trigger"]] = exp_by_trigger.get(e["trigger"], 0) + 1
if by_trigger != exp_by_trigger:
    problems.append(f"server accepted {by_trigger}, expected one per labelled event {exp_by_trigger}")
want_voice = sorted(
    pack[e["trigger"]]["voice_line"]
    for e in expected
    if "voice" in pack[e["trigger"]].get("actions", []) and pack[e["trigger"]].get("voice_line")
)
if sorted(v["line"] for v in voice) != want_voice:
    problems.append(f"voice lines {sorted(v['line'] for v in voice)} != {want_voice}")
# Fan-out: every accepted event must reach the two other officers.
for e in accepted:
    for cid, delay, _ in clients:
        if cid == e["client_id"] or e["observed_at"] < t_start + delay + 1.0:
            continue  # the sender, or an officer who had not connected yet
        evs = read(cid)
        if not any(r["kind"] == "remote" and r["trigger"] == e["trigger"] and r["client_id"] == e["client_id"] and abs(r["observed_at"] - e["observed_at"]) < 1e-3 for r in evs):
            problems.append(f"{cid} did not get {e['trigger']} from {e['client_id']}")

print("\n".join(lines))
print("\nOK" if not problems else "\nPROBLEMS:\n- " + "\n- ".join(problems))
sys.exit(1 if problems else 0)
