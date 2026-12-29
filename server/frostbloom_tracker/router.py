"""WebSocket-эндпоинт ``/ws/tracker/{guild_id}`` и раздача пака ``GET /api/tracker/{guild_id}/pack``.

Авторизация WS — первым сообщением ``{"type":"auth","token":"…"}``, как в canvas.
Токен не пишется в URL. Роль токена должна быть ``tracker`` и гильдия токена — совпадать
с ``guild_id`` в пути.
"""

from __future__ import annotations

import asyncio
import json
import logging
import re
import time

from fastapi import APIRouter, Header, HTTPException, Response, WebSocket, WebSocketDisconnect
from pydantic import ValidationError

from . import schemas
from .ports import ROLE_TRACKER, TokenStore
from .service import Outcome, TrackerService

log = logging.getLogger(__name__)

AUTH_TIMEOUT_S = 5.0
MAX_WS_MSG_BYTES = 16_384
RATE_LIMIT_BURST = 20.0
RATE_LIMIT_PER_S = 10.0
GUILD_ID_RE = re.compile(r"^[A-Za-z0-9_-]{1,64}$")


class _TokenBucket:
    def __init__(self, burst: float = RATE_LIMIT_BURST, rate: float = RATE_LIMIT_PER_S) -> None:
        self._burst = burst
        self._rate = rate
        self._tokens = burst
        self._last = time.monotonic()

    def allow(self) -> bool:
        now = time.monotonic()
        self._tokens = min(self._burst, self._tokens + (now - self._last) * self._rate)
        self._last = now
        if self._tokens >= 1.0:
            self._tokens -= 1.0
            return True
        return False


async def _receive_bounded_json(ws: WebSocket, max_bytes: int = MAX_WS_MSG_BYTES) -> object:
    text = await ws.receive_text()
    if len(text.encode("utf-8")) > max_bytes:
        raise OverflowError("message too large")
    return json.loads(text)


def build_router(service: TrackerService, tokens: TokenStore, prefix: str = "") -> APIRouter:
    router = APIRouter(prefix=prefix)

    @router.websocket("/ws/tracker/{guild_id}")
    async def tracker_ws(ws: WebSocket, guild_id: str) -> None:
        await ws.accept()
        if not GUILD_ID_RE.fullmatch(guild_id):
            await ws.send_json(schemas.auth_error("invalid guild_id"))
            await ws.close(code=4400)
            return

        try:
            raw = await asyncio.wait_for(_receive_bounded_json(ws), AUTH_TIMEOUT_S)
            auth = schemas.AuthMsg.model_validate(raw)
        except OverflowError:
            await ws.send_json(schemas.auth_error("auth payload too large"))
            await ws.close(code=4409)
            return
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

        if not service.hub.add(guild_id, ws):
            await ws.send_json(schemas.auth_error("превышен лимит подключений трекеров для гильдии"))
            await ws.close(code=4429)
            return

        await ws.send_json(
            schemas.auth_ok(
                guild_id,
                await service.announcer.session_active(guild_id),
                await service.packs.pack_version(guild_id),
            )
        )
        log.info("трекер %s подключился к гильдии %s", auth.client_id, guild_id)
        bucket = _TokenBucket()
        try:
            while True:
                try:
                    raw = await _receive_bounded_json(ws)
                except OverflowError:
                    await ws.send_json({"type": "error", "reason": "message too large"})
                    await ws.close(code=1009)
                    return
                except (json.JSONDecodeError, ValueError):
                    await ws.send_json({"type": "error", "reason": "invalid json"})
                    continue

                if not bucket.allow():
                    await ws.send_json({"type": "error", "reason": "rate limit exceeded"})
                    continue

                try:
                    msg = schemas.client_msg.validate_python(raw)
                except ValidationError:
                    await ws.send_json({"type": "error", "reason": "invalid message format"})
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

    @router.get("/api/tracker/{guild_id}/pack")
    async def get_tracker_pack(
        guild_id: str,
        response: Response,
        authorization: str | None = Header(default=None),
    ) -> dict:
        """Раздача актуального пака гильдии по токену роли ``tracker`` в заголовке Authorization."""
        if not GUILD_ID_RE.fullmatch(guild_id):
            raise HTTPException(status_code=400, detail="invalid guild_id")

        token = ""
        if authorization and authorization.startswith("Bearer "):
            token = authorization[len("Bearer "):].strip()
        if not token:
            raise HTTPException(status_code=401, detail="missing tracker bearer token")

        info = await tokens.verify(token)
        if info is None or info.role != ROLE_TRACKER or info.guild_id != guild_id:
            raise HTTPException(status_code=403, detail="token is not valid for this guild tracker")

        response.headers["Cache-Control"] = "no-store"
        response.headers["X-Content-Type-Options"] = "nosniff"

        exporter = getattr(service.packs, "export_pack", None)
        if callable(exporter):
            payload = await exporter(guild_id)
            if payload is not None:
                return payload

        version = await service.packs.pack_version(guild_id)
        return {"version": version, "triggers": []}

    return router
