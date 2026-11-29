"""WebSocket-эндпоинт ``/ws/tracker/{guild_id}``.

Авторизация — первым сообщением ``{"type":"auth","token":"…"}``, как в canvas.
Токен не пишется в URL. Роль токена должна быть ``tracker`` и гильдия токена — совпадать
с ``guild_id`` в пути.
"""

from __future__ import annotations

import asyncio
import logging

from fastapi import APIRouter, WebSocket, WebSocketDisconnect
from pydantic import ValidationError

from . import schemas
from .ports import ROLE_TRACKER, TokenStore
from .service import Outcome, TrackerService

log = logging.getLogger(__name__)

AUTH_TIMEOUT_S = 5.0


def build_router(service: TrackerService, tokens: TokenStore, prefix: str = "") -> APIRouter:
    router = APIRouter(prefix=prefix)

    @router.websocket("/ws/tracker/{guild_id}")
    async def tracker_ws(ws: WebSocket, guild_id: str) -> None:
        await ws.accept()
        try:
            raw = await asyncio.wait_for(ws.receive_json(), AUTH_TIMEOUT_S)
            auth = schemas.AuthMsg.model_validate(raw)
        except (asyncio.TimeoutError, ValidationError, ValueError):
            await ws.send_json(schemas.auth_error("первым сообщением ожидается auth"))
            await ws.close(code=4401)
            return
        except WebSocketDisconnect:
            return

        info = await tokens.verify(auth.token)
        if info is None or info.role != ROLE_TRACKER or info.guild_id != guild_id:
            await ws.send_json(schemas.auth_error("токен не подходит для трекера этой гильдии"))
            await ws.close(code=4403)
            return

        await ws.send_json(
            schemas.auth_ok(
                guild_id,
                await service.announcer.session_active(guild_id),
                await service.packs.pack_version(guild_id),
            )
        )
        service.hub.add(guild_id, ws)
        log.info("трекер %s подключился к гильдии %s", auth.client_id, guild_id)
        try:
            while True:
                raw = await ws.receive_json()
                try:
                    msg = schemas.client_msg.validate_python(raw)
                except ValidationError as e:
                    await ws.send_json({"type": "error", "reason": str(e.errors()[:1])})
                    continue
                if isinstance(msg, schemas.PingMsg):
                    await ws.send_json(schemas.PONG)
                elif isinstance(msg, schemas.EventMsg):
                    # client_id в событии принудительно = client_id из auth, чтобы подпись
                    # «кто заметил» нельзя было подделать.
                    event = msg.event.model_copy(update={"client_id": auth.client_id})
                    res = await service.handle_event(guild_id, event)
                    if res.outcome is not Outcome.ACCEPTED:
                        await ws.send_json(schemas.rejected(event.event_id, res.outcome.value))
                # повторный auth молча игнорируем
        except WebSocketDisconnect:
            pass
        finally:
            service.hub.remove(guild_id, ws)
            log.info("трекер %s отключился от гильдии %s", auth.client_id, guild_id)

    # TODO(M3): GET {prefix}/api/tracker/{guild_id}/pack — раздача пака (pack.toml + PNG zip)
    # по токену роли tracker в заголовке Authorization.

    return router
