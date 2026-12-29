"""Сообщения WebSocket и схемы пака. Зеркало ``client/src/net/protocol.rs`` и ``docs/protocol.md``."""

from __future__ import annotations

import math
from typing import Annotated, Literal, Union
from uuid import UUID

from pydantic import BaseModel, Field, TypeAdapter, field_validator

SAFE_ID_PATTERN = r"^[A-Za-z0-9_.-]{1,64}$"
SAFE_CLIENT_ID_PATTERN = r"^[A-Za-z0-9_ .-]{1,64}$"


def _require_finite(value: float | None) -> float | None:
    if value is not None and not math.isfinite(value):
        raise ValueError("value must be finite")
    return value


class TrackerEvent(BaseModel):
    """{"event_id": "uuid4", "trigger": "boss_spawn", "source": "auto", "confidence": 0.93,
    "observed_at": 1764380000.123, "client_id": "pc-name"}"""

    event_id: UUID
    trigger: str = Field(min_length=1, max_length=64, pattern=SAFE_ID_PATTERN)
    source: Literal["auto", "manual", "voice"]
    confidence: float = Field(ge=0.0, le=1.0)
    observed_at: float
    client_id: str = Field(min_length=1, max_length=64, pattern=SAFE_CLIENT_ID_PATTERN)
    elapsed_frac: float | None = Field(default=None, ge=0.0, le=1.0)

    @field_validator("confidence", "observed_at", "elapsed_frac")
    @classmethod
    def _validate_finite(cls, v: float | None) -> float | None:
        return _require_finite(v)


# --- клиент → сервер ---------------------------------------------------------

class AuthMsg(BaseModel):
    type: Literal["auth"]
    token: str = Field(min_length=1, max_length=256)
    client_id: str = Field(min_length=1, max_length=64, pattern=SAFE_CLIENT_ID_PATTERN)
    client_version: str = Field(default="", max_length=32)
    pack_version: int = Field(default=0, ge=0, le=1_000_000)


class EventMsg(BaseModel):
    type: Literal["event"]
    event: TrackerEvent


class PingMsg(BaseModel):
    type: Literal["ping"]


ClientMsg = Annotated[Union[AuthMsg, EventMsg, PingMsg], Field(discriminator="type")]
client_msg = TypeAdapter(ClientMsg)


# --- сервер → клиент ---------------------------------------------------------

def auth_ok(guild_id: str, session_active: bool, pack_version: int) -> dict:
    return {"type": "auth_ok", "guild_id": guild_id, "session_active": session_active, "pack_version": pack_version}


def auth_error(reason: str) -> dict:
    return {"type": "auth_error", "reason": reason}


def event_broadcast(event: TrackerEvent, voiced: bool) -> dict:
    return {"type": "event", "event": event.model_dump(mode="json", exclude_none=True), "voiced": voiced}


def rejected(event_id: UUID, reason: str) -> dict:
    return {"type": "rejected", "event_id": str(event_id), "reason": reason}


def session(active: bool) -> dict:
    return {"type": "session", "active": active}


def pack_updated(version: int) -> dict:
    return {"type": "pack_updated", "version": version}


PONG = {"type": "pong"}
