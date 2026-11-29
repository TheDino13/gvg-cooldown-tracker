"""Серверная часть GvG Cooldown Tracker внутри FrostBloom.

Модуль не знает внутренностей FrostBloom: всё, что нужно от бота (токены, пак гильдии,
джангл-анонсер, activity log), приходит через протоколы из ``ports``. В FrostBloom
пишутся только адаптеры к ним — см. INTEGRATION.md.

    from frostbloom_tracker import TrackerService, build_router
    service = TrackerService(redis=..., packs=..., announcer=..., activity=...)
    app.include_router(build_router(service, tokens=...))
"""

from .hub import ConnectionHub
from .router import build_router
from .service import Outcome, TrackerService

__all__ = ["ConnectionHub", "Outcome", "TrackerService", "build_router"]
