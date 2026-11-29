"""Что сервер делает с событием:

1. проверяет, что триггер есть в паке гильдии (токен уже проверен при подключении);
2. дедуп по гильдии в Redis в пределах локаута;
3. если у триггера есть ``voice`` и джангл-сессия активна — строка в очередь анонсера с приоритетом;
4. рассылает событие всем подключённым трекерам и пишет в activity log.
"""

from __future__ import annotations

import enum
import logging
import time
from dataclasses import dataclass

from redis.asyncio import Redis

from . import dedup, schemas
from .hub import ConnectionHub
from .ports import ActivityLog, JungleAnnouncer, PackStore

log = logging.getLogger(__name__)

# Поздний голос хуже, чем никакого. Часы клиента могут спешить/отставать, поэтому сервер
# режет только очень старые события; основной фильтр (10 с) — на клиенте.
MAX_EVENT_AGE_S = 30.0


class Outcome(enum.Enum):
    ACCEPTED = "accepted"
    DUPLICATE = "duplicate"
    UNKNOWN_TRIGGER = "unknown_trigger"
    STALE = "stale"


@dataclass
class Result:
    outcome: Outcome
    voiced: bool = False


class TrackerService:
    def __init__(
        self,
        redis: Redis,
        packs: PackStore,
        announcer: JungleAnnouncer,
        activity: ActivityLog,
        hub: ConnectionHub | None = None,
        clock=time.time,
    ) -> None:
        self.redis = redis
        self.packs = packs
        self.announcer = announcer
        self.activity = activity
        self.hub = hub or ConnectionHub()
        self.clock = clock

    async def handle_event(self, guild_id: str, event: schemas.TrackerEvent) -> Result:
        if self.clock() - event.observed_at > MAX_EVENT_AGE_S:
            return Result(Outcome.STALE)

        trigger = await self.packs.get_trigger(guild_id, event.trigger)
        if trigger is None:
            return Result(Outcome.UNKNOWN_TRIGGER)

        if not await dedup.claim(self.redis, guild_id, event.trigger, trigger.lockout_s, str(event.event_id)):
            return Result(Outcome.DUPLICATE)

        voiced = False
        if trigger.voice and await self.announcer.session_active(guild_id):
            voiced = await self.announcer.enqueue_priority(guild_id, trigger.voice_line)

        await self.hub.broadcast(guild_id, schemas.event_broadcast(event, voiced))
        await self.activity.write(
            guild_id,
            "tracker_event",
            {
                "trigger": event.trigger,
                "source": event.source,
                "client_id": event.client_id,
                "confidence": event.confidence,
                "voiced": voiced,
            },
        )
        return Result(Outcome.ACCEPTED, voiced)

    async def notify_session(self, guild_id: str, active: bool) -> None:
        """Вызывать из FrostBloom, когда джангл-сессия гильдии стартует или заканчивается."""
        await self.hub.broadcast(guild_id, schemas.session(active))

    async def notify_pack_updated(self, guild_id: str) -> None:
        """Вызывать, когда в паке гильдии переснят эталон (новая версия)."""
        await self.hub.broadcast(guild_id, schemas.pack_updated(await self.packs.pack_version(guild_id)))
