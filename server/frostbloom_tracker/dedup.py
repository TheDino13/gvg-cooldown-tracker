"""Дедуп по гильдии: пять офицеров с трекером = одна фраза бота, а не пять.

Ключ Redis ``tracker:{guild}:{trigger}`` с TTL = ``lockout_s`` триггера. Первый, кто
успел поставить ключ (SET NX), выигрывает; остальные в пределах локаута отбрасываются.
"""

from __future__ import annotations

from redis.asyncio import Redis


def key(guild_id: str, trigger: str) -> str:
    return f"tracker:{guild_id}:{trigger}"


async def claim(redis: Redis, guild_id: str, trigger: str, lockout_s: float, event_id: str) -> bool:
    ttl_ms = max(1, int(lockout_s * 1000))
    return bool(await redis.set(key(guild_id, trigger), event_id, nx=True, px=ttl_ms))


async def release(redis: Redis, guild_id: str, trigger: str) -> None:
    """«Сбросить таймер»: снять локаут вручную. TODO: отдать в протокол, если понадобится
    общий сброс для всей гильдии (сейчас кнопка сбрасывает таймер только локально)."""
    await redis.delete(key(guild_id, trigger))
