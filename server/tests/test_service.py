import uuid

import uuid

from frostbloom_tracker.ports import TriggerConfig
from frostbloom_tracker.schemas import TrackerEvent
from frostbloom_tracker.service import Outcome, lockout_for

from .conftest import GUILD


def ev(trigger="boss_spawn", client="pc-a", at=1_764_380_000.0, source="auto"):
    return TrackerEvent(
        event_id=uuid.uuid4(), trigger=trigger, source=source, confidence=0.93, observed_at=at, client_id=client
    )


def test_buff_lockout_uses_effect_duration_not_cooldown():
    trigger = TriggerConfig(id="city", lockout_s=25, kind="buff", timer_s=20, cooldown_s=180)
    event = ev("city")
    event.elapsed_frac = 0.25

    # (1 − 0.25) × 20 + 3 + 0.05 × 20 = 19. Через cooldown_s получилось бы 147.
    assert lockout_for(trigger, event) == 19.0


class Recorder:
    def __init__(self):
        self.sent = []

    async def send_json(self, data):
        self.sent.append(data)


async def test_five_officers_one_phrase(service, announcer, activity):
    results = [await service.handle_event(GUILD, ev(client=f"pc-{i}")) for i in range(5)]
    assert [r.outcome for r in results] == [Outcome.ACCEPTED] + [Outcome.DUPLICATE] * 4
    assert announcer.queue == [(GUILD, "boss")]
    assert len(activity.rows) == 1


async def test_no_session_no_voice_but_broadcast(service, announcer):
    announcer.active = False
    rec = Recorder()
    service.hub.add(GUILD, rec)
    r = await service.handle_event(GUILD, ev())
    assert r.outcome is Outcome.ACCEPTED and not r.voiced
    assert rec.sent[0]["type"] == "event" and rec.sent[0]["voiced"] is False


async def test_gui_only_trigger_is_not_voiced(service, announcer):
    r = await service.handle_event(GUILD, ev("enemy_heal_cut"))
    assert r.outcome is Outcome.ACCEPTED and not r.voiced
    assert announcer.queue == []


async def test_unknown_trigger_and_stale(service, clock):
    assert (await service.handle_event(GUILD, ev("nope"))).outcome is Outcome.UNKNOWN_TRIGGER
    clock.t += 60
    assert (await service.handle_event(GUILD, ev())).outcome is Outcome.STALE


async def test_future_timestamp_poisoning_is_rejected(service, clock):
    future = ev(at=clock.t + 120.0)
    assert (await service.handle_event(GUILD, future)).outcome is Outcome.STALE


async def test_dead_connection_is_dropped(service):
    class Dead:
        async def send_json(self, data):
            raise ConnectionError("gone")

    service.hub.add(GUILD, Dead())
    await service.handle_event(GUILD, ev())
    assert service.hub.count(GUILD) == 0
