# Подключение к FrostBloom

Модуль `frostbloom_tracker` не знает внутренностей бота. В FrostBloom нужно написать четыре адаптера
к протоколам из `frostbloom_tracker/ports.py` и подключить роутер.

```python
from frostbloom_tracker import TrackerService, build_router

tracker = TrackerService(
    redis=redis_client,                 # тот же redis.asyncio.Redis, что уже есть в боте
    packs=GuildPackStore(...),          # PackStore: триггеры гильдии (lockout_s, actions, voice_line)
    announcer=JungleTrackerBridge(...), # JungleAnnouncer: session_active / enqueue_priority
    activity=ActivityLogAdapter(...),   # ActivityLog: запись в owner → Logs
)
app.include_router(build_router(tracker, tokens=TokenStoreAdapter(...)))
```

## Что поменять в самом FrostBloom

1. **Роль токена `tracker`** в owner → Tokens. Токен этой роли проходит только в `/ws/tracker/*`
   (и будущий `/api/tracker/*/pack`), остальные API его отклоняют. Адаптер `TokenStore.verify`
   возвращает `TokenInfo(guild_id, role)`.
2. **Приоритетная строка в очереди анонсера.** `JungleAnnouncer.enqueue_priority(guild_id, voice_line_id)`
   ставит строку из Custom Voice Lines в начало очереди, вне окон расписания; бот проходит каналы как
   в обычном окне. Нет активной сессии — вернуть `False` (GUI и таймеры при этом работают).
3. **Хуки сессии.** Когда джангл-сессия гильдии стартует/заканчивается, вызвать
   `await tracker.notify_session(guild_id, active)`.
4. **Пак гильдии на сервере.** Хранилище триггеров (те же поля, что в `client/profiles/example/pack.toml`,
   включая `timer_s` для эффекта, `cooldown_s` для GUI и `side` для `ally`/`enemy`) и PNG-эталонов.
   В dedup по шторке используется только `timer_s`. Когда эталон переснят, поднять версию и вызвать
   `await tracker.notify_pack_updated(guild_id)`.
   Раздача пака клиентам реализована в `GET /api/tracker/{guild_id}/pack` (авторизация
   `Authorization: Bearer <tracker_token>` с проверкой роли `tracker` и `guild_id`).
5. **Синхронизация с текущим `discord_bot` (найдено при аудите репозитория):**
   - В `discord_bot/routers/tracker/pack.py` (`PackTrigger`): расширить regex `id` до `^[A-Za-z0-9_]{1,64}$`
     (сейчас `^[a-z0-9_]{1,64}$` отклоняет `enemyDesperateSurge`) и добавить необязательные поля
     `cooldown_s: float | None = Field(default=None, gt=0, le=3600)` и
     `side: Literal["ally", "enemy", "neutral"] = "neutral"`.
   - В `discord_bot/web_dashboard.py` (`auth_middleware`): разрешить `ROLE_TRACKER` доступ только
     к `GET /api/tracker/{guild_id}/pack` (либо монтировать этот эндпоинт с собственной проверкой
     `DashboardTokenStore`, оставляя все остальные `/api/*` закрытыми для `ROLE_TRACKER`).
   - В `discord_bot/routers/tracker/service.py` и `ws.py`: перенести проверку `MAX_FUTURE_SKEW_S = 10.0`,
     лимит размера кадра (`16 КБ`) и per-connection rate-limit из `server/frostbloom_tracker/`.
6. **Activity log.** Записи `tracker_event` с полями `trigger, source, client_id, confidence, voiced`.

## Тесты

```bash
pip install -e ".[test]"
pytest
```

Тест `test_ctrl_alt_b_on_two_pcs_gives_one_phrase_and_timer_for_both` — серверная половина критерия
готовности M0.

## Допущения

- FrostBloom — один процесс. При нескольких воркерах `ConnectionHub` нужно перевести на Redis pub/sub.
- Кнопка «сбросить таймер» сбрасывает только локальный таймер; общий сброс (`dedup.release`) в протокол не выведен.
