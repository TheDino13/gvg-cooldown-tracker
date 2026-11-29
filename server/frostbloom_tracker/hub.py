"""Подключённые трекеры по гильдиям и рассылка событий всем."""

from __future__ import annotations

import asyncio
import logging
from collections import defaultdict
from typing import Protocol

log = logging.getLogger(__name__)


class Sendable(Protocol):
    async def send_json(self, data: dict) -> None: ...


class ConnectionHub:
    """Хранится в памяти процесса.

    Допущение: FrostBloom работает одним процессом. Если воркеров несколько, рассылку
    нужно вести через Redis pub/sub (канал ``tracker:{guild}:events``) — TODO.
    """

    def __init__(self) -> None:
        self._by_guild: dict[str, set[Sendable]] = defaultdict(set)

    def add(self, guild_id: str, ws: Sendable) -> None:
        self._by_guild[guild_id].add(ws)

    def remove(self, guild_id: str, ws: Sendable) -> None:
        conns = self._by_guild.get(guild_id)
        if conns is not None:
            conns.discard(ws)
            if not conns:
                del self._by_guild[guild_id]

    def count(self, guild_id: str) -> int:
        return len(self._by_guild.get(guild_id, ()))

    async def broadcast(self, guild_id: str, data: dict) -> None:
        conns = list(self._by_guild.get(guild_id, ()))
        results = await asyncio.gather(*(c.send_json(data) for c in conns), return_exceptions=True)
        for conn, res in zip(conns, results):
            if isinstance(res, Exception):
                log.info("трекер отвалился при рассылке: %s", res)
                self.remove(guild_id, conn)
