"""Real FrostBloom web app (web_dashboard) on localhost with the database stubbed out.

Used by e2e/run_e2e.py; can also be started by hand to point a real tracker client at it:

    FROSTBLOOM_DIR=../discord_bot python e2e/frostbloom_local.py --pack client/profiles/example/pack.toml

What is real: web_dashboard.app, /ws/tracker/{guild_id}, token role check, the guild pack
store, TrackerService (dedup, priority lane, fan-out), Redis if REDIS_URL answers.
What is fake: the database (tokens, feature config, event_log) and the Jungle Announcer cog,
which records voice lines instead of speaking. Everything observable goes to --log as JSONL.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
import tomllib
from pathlib import Path
from unittest.mock import AsyncMock, MagicMock

ap = argparse.ArgumentParser()
ap.add_argument("--pack", required=True, help="client pack.toml; seeded as the guild pack")
ap.add_argument("--guild", default="123")
ap.add_argument("--port", type=int, default=8765)
ap.add_argument("--log", default="frostbloom_events.jsonl")
ap.add_argument("--tokens", default="trk-a,trk-b,trk-c", help="tracker tokens for --guild")
ap.add_argument(
    "--voice-lines",
    default="boss,enemy_x,city_protection,zeal,heal_cut,double_damage,regroup",
    help="comma-separated Custom Voice Lines known to the announcer",
)
ap.add_argument("--session", choices=["on", "off"], default="on", help="is a jungle session live")
args = ap.parse_args()

log_path = Path(args.log).resolve()
pack_path = Path(args.pack).resolve()
bot_dir = Path(os.environ.get("FROSTBLOOM_DIR", "../discord_bot")).resolve()
sys.path.insert(0, str(bot_dir))
os.chdir(bot_dir)  # templates/static are resolved relative to the bot

# Match main.py/run_web.py: load the bot's .env before routers.tracker reads
# REDIS_URL at import time. Explicit process environment still wins.
from dotenv import load_dotenv  # noqa: E402

load_dotenv(bot_dir / ".env")
os.environ.setdefault("OWNER_TOKEN", "local-owner")

import database as db_mod  # noqa: E402

LOG = open(log_path, "a", buffering=1, encoding="utf-8")


def log(kind: str, **kw) -> None:
    LOG.write(json.dumps({"t": time.time(), "kind": kind, **kw}, ensure_ascii=False) + "\n")


tokens = {t: {"role": "tracker", "guild_id": args.guild, "label": t} for t in args.tokens.split(",")}
tokens["adm-local"] = {"role": "admin", "guild_id": args.guild}
store: dict = {}


async def get_token_access(token):
    return tokens.get(token)


async def get_feature_config(guild_id, key):
    return dict(store.get((guild_id, key), {}))


async def set_feature_config(guild_id, key, cfg):
    store[(guild_id, key)] = cfg


async def log_event(guild_id, event_type, actor_id=None, target_id=None, detail=None):
    log("activity", guild=guild_id, type=event_type, actor=actor_id, target=target_id, detail=detail)


db = db_mod.db
db._pool = MagicMock()
db._pool.close = AsyncMock()
db.execute = AsyncMock(return_value="INSERT 0 1")
db.fetchone = AsyncMock(return_value=None)
db.fetchall = AsyncMock(return_value=[])
db.get_token_access = get_token_access
db.get_feature_config = get_feature_config
db.set_feature_config = set_feature_config
db.log_event = log_event

import routers.tracker as tr  # noqa: E402
import web_dashboard  # noqa: E402

# Guild pack = the client's pack.toml (server keeps only what it needs to decide).
pack = tomllib.loads(pack_path.read_text(encoding="utf-8"))
triggers = {}
pack_fields = {
    "id", "kind", "label", "description", "lockout_s", "actions", "voice_line", "timer_s", "cooldown_s",
    "template", "threshold", "min_frames", "hotkey", "short_label", "icon",
    "category", "side", "long_cooldown", "show_last_s", "toast",
}
for t in pack.get("trigger", []):
    triggers[t["id"]] = {k: v for k, v in t.items() if k in pack_fields}
    triggers[t["id"]]["template"] = str(triggers[t["id"]].get("template") or "") or None
store[(args.guild, "tracker_pack")] = {"version": int(pack["pack"]["version"]), "triggers": triggers}


class RecordingAnnouncer:
    """Record priority lines and reject refs missing from Custom Voice Lines."""

    def __init__(self, line_ids):
        self.line_ids = set(line_ids)

    def is_session_active(self, guild_id):
        return args.session == "on"

    async def enqueue_priority_line(self, guild_id, ref):
        ref = str(ref).strip()
        if ref not in self.line_ids:
            log("voice_rejected", guild=guild_id, line=ref)
            return False
        log("voice", guild=guild_id, line=ref)
        return True


known_lines = {line.strip() for line in args.voice_lines.split(",") if line.strip()}
tr.announcer_bridge.attach(RecordingAnnouncer(known_lines))

# Wrap the service so every accepted/rejected event is visible in the log.
_orig = tr.tracker.handle_event


async def handle_event(guild_id, event):
    res = await _orig(guild_id, event)
    log("server_event", guild=guild_id, trigger=event.trigger, client_id=event.client_id, source=event.source,
        outcome=res.outcome.value, voiced=res.voiced, observed_at=event.observed_at, lag_s=round(time.time() - event.observed_at, 3))
    return res


tr.tracker.handle_event = handle_event


if __name__ == "__main__":
    import uvicorn

    log("server_start", port=args.port, guild=args.guild, redis=os.environ.get("REDIS_URL"))
    uvicorn.run(web_dashboard.app, host="127.0.0.1", port=args.port, log_level="warning")
