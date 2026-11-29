"""Фейки портов FrostBloom для тестов."""

from __future__ import annotations

import fakeredis
import pytest

from frostbloom_tracker import TrackerService
from frostbloom_tracker.ports import ROLE_TRACKER, TokenInfo, TriggerConfig

GUILD = "123"


class FakeTokens:
    def __init__(self) -> None:
        self.tokens = {
            "good": TokenInfo(GUILD, ROLE_TRACKER, "arseniy"),
            "other-guild": TokenInfo("999", ROLE_TRACKER),
            "admin": TokenInfo(GUILD, "admin"),
        }

    async def verify(self, token: str) -> TokenInfo | None:
        return self.tokens.get(token)


class FakePacks:
    def __init__(self) -> None:
        self.triggers = {
            "boss_spawn": TriggerConfig("boss_spawn", 120, frozenset({"voice", "gui"}), "boss"),
            "enemy_heal_cut": TriggerConfig("enemy_heal_cut", 45, frozenset({"gui"})),
        }

    async def get_trigger(self, guild_id: str, trigger_id: str) -> TriggerConfig | None:
        return self.triggers.get(trigger_id) if guild_id == GUILD else None

    async def pack_version(self, guild_id: str) -> int:
        return 1


class FakeAnnouncer:
    def __init__(self, active: bool = True) -> None:
        self.active = active
        self.queue: list[tuple[str, str]] = []

    async def session_active(self, guild_id: str) -> bool:
        return self.active

    async def enqueue_priority(self, guild_id: str, voice_line_id: str) -> bool:
        if not self.active:
            return False
        self.queue.append((guild_id, voice_line_id))
        return True


class FakeLog:
    def __init__(self) -> None:
        self.rows: list[tuple[str, str, dict]] = []

    async def write(self, guild_id: str, kind: str, payload: dict) -> None:
        self.rows.append((guild_id, kind, payload))


class Clock:
    def __init__(self, t: float = 1_764_380_000.0) -> None:
        self.t = t

    def __call__(self) -> float:
        return self.t


@pytest.fixture
def clock() -> Clock:
    return Clock()


@pytest.fixture
def announcer() -> FakeAnnouncer:
    return FakeAnnouncer()


@pytest.fixture
def activity() -> FakeLog:
    return FakeLog()


@pytest.fixture
def service(announcer, activity, clock) -> TrackerService:
    return TrackerService(
        redis=fakeredis.FakeAsyncRedis(),
        packs=FakePacks(),
        announcer=announcer,
        activity=activity,
        clock=clock,
    )
