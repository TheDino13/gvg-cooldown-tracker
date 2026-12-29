"""Что сервер делает с событием:

1. проверяет валидность временной метки (не слишком старое и не из далёкого будущего);
2. проверяет, что триггер есть в паке гильдии (токен уже проверен при подключении);
3. дедуп по гильдии в Redis в пределах локаута;
4. если у триггера есть ``voice`` и джангл-сессия активна — строка в очередь анонсера с приоритетом;
5. рассылает событие всем подключённым трекерам и пишет в activity log.
"""

from __future__ import annotations

import enum
import logging
import math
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
# Защита от отравления таймеров будущей меткой времени (clock skew tolerance = 10 с).
MAX_FUTURE_SKEW_S = 10.0

# Бафф держится в локауте до конца ЭФФЕКТА плюс хвост (кадры офицеров расходятся на задержку).
BUFF_TAIL_S = 3.0
# ...плюс 5 % длительности эффекта timer_s, не cooldown_s: шторка читается с точностью около 1/36 круга.
BUFF_TAIL_FRAC = 0.05
MIN_LOCKOUT_S = 0.5
MAX_LOCKOUT_S = 3600.0


def lockout_for(trigger, event) -> float:
    """Локаут по гильдии. Для баффа — до конца ЭФФЕКТА по шторке, а не ``lockout_s``
    от первого события: иначе офицер, у которого кадр отстаёт на секунду, под конец баффа
    объявляет его второй раз (видно в e2e/run_e2e.py). Используется только ``timer_s``;
    ``cooldown_s`` здесь намеренно не участвует. Так же сделано в FrostBloom."""
    elapsed = getattr(event, "elapsed_frac", None)
    if trigger.kind == "buff" and trigger.timer_s and elapsed is not None:
        raw = (1.0 - min(max(elapsed, 0.0), 1.0)) * trigger.timer_s + BUFF_TAIL_S + BUFF_TAIL_FRAC * trigger.timer_s
    else:
        raw = trigger.lockout_s
    if not math.isfinite(raw):
        return MIN_LOCKOUT_S
    return min(max(raw, MIN_LOCKOUT_S), MAX_LOCKOUT_S)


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
        now = self.clock()
        age = now - event.observed_at
        if not math.isfinite(age) or age > MAX_EVENT_AGE_S or age < -MAX_FUTURE_SKEW_S:
            return Result(Outcome.STALE)

        trigger = await self.packs.get_trigger(guild_id, event.trigger)
        if trigger is None:
            return Result(Outcome.UNKNOWN_TRIGGER)

        if not await dedup.claim(self.redis, guild_id, event.trigger, lockout_for(trigger, event), str(event.event_id)):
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
