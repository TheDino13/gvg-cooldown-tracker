"""Что модулю нужно от FrostBloom. В боте пишутся адаптеры к этим протоколам.

Допущения (уточнить по коду FrostBloom):
- токены уже хранятся в боте и проверяются так же, как в canvas; добавляется роль ``tracker``,
  которая не даёт доступа к остальным API;
- пак гильдии (триггеры с ``lockout_s``, ``actions``, ``voice_line``) хранится на сервере —
  озвучивать или нет, решает сервер по своему паку, а не по полю от клиента;
- у гильдии одна джангл-сессия, ищется по ``guild_id``.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Protocol

ROLE_TRACKER = "tracker"


@dataclass(frozen=True)
class TokenInfo:
    guild_id: str
    role: str
    name: str = ""


@dataclass(frozen=True)
class TriggerConfig:
    id: str
    lockout_s: float
    actions: frozenset[str] = field(default_factory=lambda: frozenset({"gui"}))
    voice_line: str | None = None
    kind: str = "manual"
    # Длительность эффекта для шторки/dedup, не КД.
    timer_s: float | None = None
    # КД для GUI клиентов. Сохраняется в паке, но не используется в lockout_for.
    cooldown_s: float | None = None

    @property
    def voice(self) -> bool:
        return "voice" in self.actions and self.voice_line is not None


class TokenStore(Protocol):
    async def verify(self, token: str) -> TokenInfo | None:
        """Токен из owner → Tokens. None — неизвестен или отозван."""


class PackStore(Protocol):
    async def get_trigger(self, guild_id: str, trigger_id: str) -> TriggerConfig | None: ...

    async def pack_version(self, guild_id: str) -> int: ...


class JungleAnnouncer(Protocol):
    async def session_active(self, guild_id: str) -> bool: ...

    async def enqueue_priority(self, guild_id: str, voice_line_id: str) -> bool:
        """Поставить строку из Custom Voice Lines в очередь анонсера с приоритетом, вне окон
        расписания. Бот проходит каналы так же, как в обычном окне. False — сессии нет."""


class ActivityLog(Protocol):
    async def write(self, guild_id: str, kind: str, payload: dict) -> None:
        """Запись в activity log (видно в owner → Logs)."""
