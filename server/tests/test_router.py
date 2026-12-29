import time
import uuid

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient

from frostbloom_tracker import build_router

from .conftest import GUILD, FakeTokens


@pytest.fixture
def client(service, clock):
    clock.t = time.time()
    app = FastAPI()
    app.include_router(build_router(service, FakeTokens()))
    return TestClient(app)


def auth(ws, token="good", client_id="pc-a"):
    ws.send_json({"type": "auth", "token": token, "client_id": client_id, "client_version": "0.1.0", "pack_version": 1})
    return ws.receive_json()


def event(trigger="boss_spawn", client_id="spoofed"):
    return {
        "type": "event",
        "event": {
            "event_id": str(uuid.uuid4()),
            "trigger": trigger,
            "source": "manual",
            "confidence": 1.0,
            "observed_at": time.time(),
            "client_id": client_id,
        },
    }


@pytest.mark.parametrize("token", ["bad", "other-guild", "admin"])
def test_rejects_wrong_tokens(client, token):
    with client.websocket_connect(f"/ws/tracker/{GUILD}") as ws:
        assert auth(ws, token)["type"] == "auth_error"


def test_ctrl_alt_b_on_two_pcs_gives_one_phrase_and_timer_for_both(client, announcer):
    """Критерий готовности M0."""
    with client.websocket_connect(f"/ws/tracker/{GUILD}") as a, client.websocket_connect(f"/ws/tracker/{GUILD}") as b:
        assert auth(a, client_id="pc-a")["type"] == "auth_ok"
        assert auth(b, client_id="pc-b")["type"] == "auth_ok"

        a.send_json(event())
        got_a, got_b = a.receive_json(), b.receive_json()
        assert got_a["type"] == got_b["type"] == "event"
        assert got_b["event"]["client_id"] == "pc-a"  # подпись берётся из auth, не из события
        assert got_b["voiced"] is True

        second = event()
        b.send_json(second)
        assert b.receive_json() == {"type": "rejected", "event_id": second["event"]["event_id"], "reason": "duplicate"}
        assert announcer.queue == [(GUILD, "boss")]


def test_ping(client):
    with client.websocket_connect(f"/ws/tracker/{GUILD}") as ws:
        auth(ws)
        ws.send_json({"type": "ping"})
        assert ws.receive_json() == {"type": "pong"}


def test_rejects_oversized_and_malformed_ws_messages(client):
    with client.websocket_connect(f"/ws/tracker/{GUILD}") as ws:
        assert auth(ws)["type"] == "auth_ok"
        ws.send_text("{not valid json")
        assert ws.receive_json() == {"type": "error", "reason": "invalid json"}

        ws.send_text("x" * 20_000)
        assert ws.receive_json() == {"type": "error", "reason": "message too large"}


def test_pack_endpoint_enforces_tracker_role_and_guild_scope(client):
    assert client.get(f"/api/tracker/{GUILD}/pack").status_code == 401
    assert client.get(f"/api/tracker/{GUILD}/pack", headers={"Authorization": "Bearer bad"}).status_code == 403
    assert client.get(f"/api/tracker/{GUILD}/pack", headers={"Authorization": "Bearer admin"}).status_code == 403
    assert client.get(f"/api/tracker/{GUILD}/pack", headers={"Authorization": "Bearer other-guild"}).status_code == 403

    r = client.get(f"/api/tracker/{GUILD}/pack", headers={"Authorization": "Bearer good"})
    assert r.status_code == 200
    assert r.headers.get("cache-control") == "no-store"
    body = r.json()
    assert body["version"] == 1
    assert {t["id"] for t in body["triggers"]} == {"boss_spawn", "enemy_heal_cut"}
