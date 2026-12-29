"""Подключённые трекеры по гильдиям и рассылка событий всем."""

from __future__ import annotations

import asyncio
import logging
from collections import defaultdict
from typing import Protocol

log = logging.getLogger(__name__)

MAX_CONNS_PER_GUILD = 64
SEND_TIMEOUT_S = 2.0


class Sendable(Protocol):
    async def send_json(self, data: dict) -> None: ...


class ConnectionHub:
    """Хранится в памяти процесса.

    Допущение: FrostBloom работает одним процессом. Если воркеров несколько, рассылку
    нужно вести через Redis pub/sub (канал ``tracker:{guild}:events``).
    """

    def __init__(self, max_conns_per_guild: int = MAX_CONNS_PER_GUILD) -> None:
        self._by_guild: dict[str, set[Sendable]] = defaultdict(set)
        self._max_conns_per_guild = max_conns_per_guild

    def add(self, guild_id: str, ws: Sendable) -> bool:
        conns = self._by_guild[guild_id]
        if ws not in conns and len(conns) >= self._max_conns_per_guild:
            return False
        conns.add(ws)
        return True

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
        if not conns:
            return

        async def _send_one(conn: Sendable) -> None:
            await asyncio.wait_for(conn.send_json(data), SEND_TIMEOUT_S)

        results = await asyncio.gather(*(_send_one(c) for c in conns), return_exceptions=True)
        for conn, res in zip(conns, results):
            if isinstance(res, Exception):
                log.info("трекер отвалился при рассылке: %s", res)
                self.remove(guild_id, conn)
