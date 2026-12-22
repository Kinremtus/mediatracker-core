# `/api/v1` — контракт

Дата: 2026-12-22. Сервер: этот репозиторий (AGPL). Клиент живёт отдельно
(`mediatracker-ui`) и ходит сюда только по HTTP; общих крейтов нет, контракт —
только этот JSON.

Реализовано: `bootstrap`, auth-потоки (`auth/login`, `auth/register`,
`auth/forgot-password`, `auth/reset-password`, `auth/logout`), `me`,
трекинг (`GET/POST/PATCH/DELETE /tracking`), метаданные трекинга
(`GET /media/{provider}/{external_id}`), эпизоды (`episodes`,
`episodes/{n}/watched`) и главы (`chapters`, `chapters/{n}/read`), сезоны
(`seasons`, `seasons/{n}/episodes`, переключатели watched), календарь
(`GET /calendar`), статистика (`GET /stats`), настройки (`GET/PATCH /settings`,
`POST /settings/password`, `POST /settings/telegram`, `POST
/settings/telegram/test`), ручное добавление (`POST /tracking/manual`) и
удаление аккаунта (`DELETE /account`).

Сервер не содержит внешних адаптеров источников: поиска и загрузки метаданных
из внешних сервисов нет. Медиа-строки создаются ручным добавлением; каталоги
эпизодов, глав и расписания читаются из локальной БД. Готовый SPA-бандл
раздаётся из `SPA_DIR`.

Реализация: `src/lib.rs` (`build_router`), `src/api/`, `crates/api-types/`.
Тесты: `tests/api_contract.rs`.

## Общее

- База: `/api/v1`, same-origin. CORS нет; вся UI-поверхность — SPA-бандл с
  того же origin.
- Сессия — cookie `session_id`: `HttpOnly; Secure; SameSite=Lax; Path=/;
  Max-Age=2592000`; её выдают `auth/login`, проверяют все защищённые ручки.
- Без валидной сессии защищённые ручки отвечают `401` JSON, **не**
  редиректом.
- Тело запроса: `Content-Type: application/json`. Иначе `415`.
- Неизвестный путь под `/api/v1`: `404` в том же конверте ошибки.

### Раздача SPA

- Бандл лежит в `SPA_DIR` (по умолчанию `spa`; в образе `/app/spa`):
  `index.html` и `pkg/mediatracker_ui_web.js`, `pkg/mediatracker_ui_web_bg.wasm`.
- `GET /` и любой GET/HEAD путь без расширения вне `/api/*`, `/health`,
  `/metrics` отдают `index.html` (history fallback для клиентских маршрутов
  `/login`, `/tracking/manual`, …).
- Файлы бандла: `Cache-Control: no-cache` + `ETag`; `If-None-Match` даёт `304`.
  `pkg/*.wasm` отдаётся как `application/wasm`, JS — `text/javascript`.
- Отсутствующий файл с расширением (`/pkg/missing.js`, `/favicon.ico`) — `404`
  (не `index.html`); попытка выйти из `SPA_DIR` (`..`, скрытые сегменты) —
  `404`; не-GET/HEAD — `405`; если `index.html` нет — `503`.
- Старые `/api/*` пути удалены и отвечают `404 not_found` в JSON-конверте.
- Все ответы (включая SPA) несут `Content-Security-Policy`
  (`script-src`/`style-src` с `'unsafe-inline'` для bootstrap `index.html`,
  `'wasm-unsafe-eval'`), `X-Content-Type-Options`, `X-Frame-Options`,
  `Referrer-Policy`, `Strict-Transport-Security`, `Permissions-Policy`.

## Ошибки

Любая ошибка — один конверт:

```json
{"error":{"code":"validation","message":"...","fields":{"password":"..."}}}
```

`fields` присутствует только у `422` и только с непустой картой.

| HTTP | `code` | Когда |
| --- | --- | --- |
| 400 | `invalid_json` | тело не разбирается как JSON |
| 400 | `invalid_query` | строка запроса не разбирается под параметры ручки |
| 400 | `invalid_path` | сегмент пути не той формы (не число) |
| 400 | `invalid_token` | ссылка сброса пароля неизвестна, истекла или уже использована |
| 401 | `unauthorized` | нет cookie, сессия неизвестна или истекла |
| 401 | `invalid_credentials` | неверная пара логин/пароль (не говорит, что именно) |
| 404 | `not_found` | неизвестный путь под `/api/v1` |
| 409 | `conflict` | ручной тайтл с таким названием и типом уже есть |
| 415 | `unsupported_media_type` | не `application/json` |
| 422 | `validation` | поля пустые или тело не совпало со схемой |
| 429 | `rate_limited` | превышен лимит; заголовок `Retry-After` в секундах |
| 502 | `upstream_error` | внешний сервис (Telegram, ...) не принял запрос |
| 503 | `unavailable` | у восстановления пароля нет канала доставки (email/Telegram не настроены) |
| 500 | `internal` | серверная ошибка, детали только в логе |

Тексты `message` английские и технические — клиент их не показывает.

## `GET /api/v1/bootstrap`

Один запрос на первый экран: пользователь, счётчики сайдбара, реестры,
возможности сервера.

```json
{
  "user": {
    "id": "6f1c3b0e-6a52-4a3f-9a1d-0a2f5c7e8b11",
    "username": "alice",
    "email": "alice@example.com",
    "role": "user",
    "default_search_type": "movie"
  },
  "counts": {"in_progress": 3, "completed": 12, "planned": 7, "dropped": 1, "paused": 2},
  "media_types": ["anime", "manga", "manhwa", "manhua", "novel", "comic",
                  "other-comics", "movie", "series", "dramas", "cartoons",
                  "animated-movies", "game", "book"],
  "statuses": ["in_progress", "completed", "planned", "dropped", "paused"],
  "features": {"admin": false, "telegram": true}
}
```

- `media_types` — 14 ключей в порядке реестра; `statuses` — 5 ключей в порядке
  реестра. Подписи и иконки остаются на сервере: ключ — стабильная часть
  контракта, presentation выбирает клиент.
- `user.default_search_type` **отсутствует**, если пользователь ничего не
  выбирал (не `null`, не `""`). Сервер отдаёт поле только со значением.
- `counts` — по одному счётчику на каждый статус, `paused` включён (клиент
  может его игнорировать: лишние поля в ответах допустимы).
- `features.admin` — роль `admin`/`moderator` (зарезервировано под будущие админ-ручки).
- `features.telegram` — на сервере задан `TELEGRAM_BOT_TOKEN`, а не настройка
  конкретного пользователя.
- Ошибки: `401`.

## `POST /api/v1/auth/login`

Запрос:

```json
{"username":"alice","password":"hunter2"}
```

Успех — `200`, `Set-Cookie: session_id=...` (атрибуты выше) и тело:

```json
{"user":{ … как в bootstrap … }}
```

| Статус | Когда |
| --- | --- |
| 200 | пара верна; сессия создана |
| 401 | `invalid_credentials` — пользователя нет или пароль неверен |
| 415 | тело не JSON |
| 422 | пустые `username`/`password` или отсутствует поле; в `fields` — имена |
| 429 | больше `RATE_LIMIT_PER_MIN` попыток с одного IP в минуту |

Лимит общий с остальными публичными `auth/*` ручками (register, forgot,
reset): `429` + `Retry-After`. `401` умышленно одинаков для «нет пользователя»
и «неверный пароль».

## `POST /api/v1/auth/register`

Регистрация без автоматического входа: после успеха клиент идёт на логин.
Тело: `{username, email, password}`.

- `username` trim, непустой, ≤ 50 символов; `email` trim, непустой, содержит
  `@`, ≤ 255; `password` непустой, ≥ 6 символов. Нарушение — `422 validation`
  с `fields` (`username`, `email`, `password`).
- `201 {"user": { … UserDto … }}` с ролью `user`, **без** `Set-Cookie`.
- `409 conflict` — username или email уже заняты (общее сообщение, не говорит
  что именно).
- Лимит общий с `auth/login`, `auth/forgot-password` и `auth/reset-password`:
  `429 rate_limited` + `Retry-After`.
- Ошибки: `400 invalid_json`, `409 conflict`, `415`, `422`, `429`.

## `POST /api/v1/auth/forgot-password`

Тело: `{"email": "…"}`.

- `202 {"sent": true}` — запрос принят. Ответ одинаков для существующего и
  неизвестного email (анти-энумерация); при существующем email создаётся
  одноразовый токен на 1 час и ссылка уходит по настроенному каналу
  (email через Resend или Telegram).
- `503 unavailable` — нет ни одного канала доставки (Resend не настроен и
  Telegram-бот недоступен).
- `422 fields.email` — пустой email или не содержит `@` / длиннее 255.
- `500 internal` — ошибка БД.
- Ошибки: `400 invalid_json`, `415`, `422`, `429`, `503`.

## `GET /api/v1/auth/reset-password?token=…`

Проверка ссылки до показа формы нового пароля.

- `200 {"valid": true}` — токен существует, не истёк и ещё не использован.
- `422 fields.token` — токен отсутствует или пустой.
- `400 invalid_token` — токен неизвестен, истёк или уже использован.
- `400 invalid_query` — строка запроса не разбирается.
- Ошибки: `422`, `400 invalid_token`, `400 invalid_query`, `429`.

## `POST /api/v1/auth/reset-password`

Тело: `{token, password, confirm_password}`.

- `password` ≥ 6 символов, `confirm_password` совпадает с `password`, `token`
  непустой; иначе `422 validation` с `fields` (`token`, `password`,
  `confirm_password`).
- `204` без тела — пароль изменён (Argon2); токен одноразовый (все токены
  пользователя удалены), все сессии пользователя удалены. Клиент переходит
  на `/login`.
- `400 invalid_token` — ссылка неизвестна, истекла или уже использована.
- Ошибки: `400 invalid_json`, `400 invalid_token`, `415`, `422`, `429`,
  `500`.

## `POST /api/v1/auth/logout`

Успех — `204` без тела и `Set-Cookie: session_id=; Path=/; HttpOnly; Secure;
SameSite=Lax; Max-Age=0`. Сессия удаляется на сервере до очистки cookie.

Ошибки: `401`, если сессии уже нет (cookie не чистится — клиент удаляет её сам).

## `GET /api/v1/me`

`200 {"user":{...}}` или `401`.

## `GET /api/v1/tracking`

Список трекинга пользователя, `updated_at` по убыванию. Пагинации в этом срезе
нет.

Параметры (все необязательные, пустое значение = «все»):

| Параметр | Значения |
| --- | --- |
| `status` | `in_progress`, `completed`, `planned`, `dropped`, `paused` |
| `type` | 14 ключей из `bootstrap.media_types` |
| `q` | подстрока названия, регистронезависимо; по краям обрезается |

Неизвестный `status`/`type` — `422` с `fields`. Ошибки: `401`.

```json
{
  "items": [
    {
      "entry": {
        "id": "0d1f…",
        "status": "in_progress",
        "rating": 8.5,
        "progress": 3,
        "created_at": "2026-12-01T10:00:00Z",
        "updated_at": "2026-12-14T12:30:00Z"
      },
      "media": {
        "provider": "shikimori",
        "external_id": "20",
        "media_type": "anime",
        "title": "Naruto",
        "title_english": "Naruto",
        "title_native": "ナルト",
        "title_russian": "Наруто",
        "poster_url": "https://example.com/poster.jpg",
        "media_status": "released",
        "score": 7.9,
        "format_type": "TV",
        "year": 2002,
        "episodes": 220,
        "chapters": null,
        "volumes": null,
        "pages": null,
        "runtime_minutes": null,
        "playtime_hours": null,
        "genres": ["Экшен", "Приключения"]
      },
      "progress": {
        "value": 3,
        "total": 220,
        "unit": "эп.",
        "has_progress": true,
        "can_increment": true,
        "can_decrement": true
      },
      "bonus": null
    }
  ]
}
```

- `progress` не требует запросов к таблицам глав: `value`, `total`, `unit`,
  `can_increment`/`can_decrement` вычисляются из строки трекинга и медиа.
- `bonus` в списке **всегда `null`**: бонусные главы считаются обходом
  `series_chapters`, и делать это на каждый элемент списка — N+1. Полный ряд
  с бонусами отдаёт `PATCH`.
- `total: null` — у типа нет известного общего числа (например, у игры без
  времени прохождения); `has_progress: false` — у типа нет шагового прогресса
  (фильмы, дорамы).

## `PATCH /api/v1/tracking/{id}`

Тело (все поля необязательные, но должно быть хотя бы одно):

```json
{"status": "completed", "rating": 9.5, "progress": 7}
```

| Поле | Смысл |
| --- | --- |
| `status` | ключ статуса; неизвестный → `422` |
| `rating` | `0..=10`; вне диапазона → `422` |
| `progress` | абсолютное значение, `>= 0` |
| `increment` | дельта к текущему прогрессу; итог не уходит ниже нуля |
| `bonus_increment` | шаг отдельного счётчика бонусных глав (`±1`); **должен быть единственным полем** |

Правила сочетаний (нарушение → `422` с `fields`):

- `progress` и `increment` взаимоисключающие;
- `bonus_increment` не сочетается ни с чем: бонусные главы — отдельный
  счётчик, остальные поля были бы молча проигнорированы;
- `status` и `rating` сочетаются с `progress` или `increment`.

Успех — `200 TrackingItem` (та же форма, что элемент списка, но `bonus` —
объект):

```json
{"bonus": {"read": 2, "total": 5, "can_increment": true, "can_decrement": true}}
```

`404` — запись не существует или принадлежит другому пользователю. Сервер
перечитывает запись после обновления: `update_entry` синхронизирует
поэпизодный прогресс, и карточка должна показывать состояние БД.

## `DELETE /api/v1/tracking/{id}`

`204` без тела. `404` — записи нет или она чужая. Повторный `DELETE` даёт
`404`. Запись удаляется из БД, счётчики `bootstrap` меняются.

## `GET /api/v1/media/{provider}/{external_id}?type=`

Медиа-карточка. `type` обязателен (`422` без него — дефолта «movie» нет).
Карточка читает **только локальные данные**: строку `media_items` (ручное
добавление или ранее сохранённую запись). Если строки нет — `404`.

```json
{
  "media": {
    "provider": "shikimori", "external_id": "20", "media_type": "anime",
    "title": "Naruto", "title_english": "Naruto", "title_native": "ナルト",
    "title_russian": "Наруто", "poster_url": "https://example.com/poster.jpg",
    "media_status": "released", "score": 7.9, "format_type": "TV", "year": 2002,
    "episodes": 220, "chapters": null, "volumes": null, "pages": null,
    "runtime_minutes": null, "playtime_hours": null,
    "genres": ["Экшен"], "themes": [], "description": "…",
    "authors": [], "artists": [], "studios": ["Pierrot"], "publishers": [],
    "aired_from": "2002-10-03", "aired_to": "2007-02-08",
    "premiered_season": "fall", "premiered_year": 2002,
    "broadcast": null, "source": "manga", "duration": "23 мин.",
    "completed": true, "licensed": true,
    "mal_id": 20, "shikimori_id": 20, "seasons": null
  },
  "tracking": {"id": "…", "status": "in_progress", "rating": 8.5, "progress": 3,
               "created_at": "…", "updated_at": "…"},
  "progress": {"value": 3, "total": 220, "unit": "эп.", "has_progress": true,
               "can_increment": true, "can_decrement": true},
  "bonus": null,
  "chapter_counts": null
}
```

- `tracking` — `null`, если титул не отслеживается; тогда `progress.value = 0`,
  но границы `+`/`−` всё равно посчитаны по `total`.
- `progress.total` — эффективный счётчик: для главных типов он поднимается по
  сохранённым строкам глав, ручной счёт (`chapters_manual`) не перебивается.
  `media.chapters`/`media.episodes` — сохранённые значения строки.
- `bonus` и `chapter_counts` есть только у главных типов (`manga`, `manhwa`,
  `manhua`, `novel`, `other-comics`, `comic`); у остальных — `null`.
- `media.description` очищен; списки людей/жанров — массивы (пустой массив =
  нет данных).
- Ошибки: `401`; `404`; `422` на отсутствующий/неизвестный `type`;
  `400 invalid_query`.

## `POST /api/v1/tracking`

Добавить в трекинг тайтл, который сервер уже знает локально (строка
`media_items` — например, созданная ручным добавлением).

```json
{"provider": "shikimori", "external_id": "20", "media_type": "anime", "status": "in_progress"}
```

- `provider`, `external_id`, `media_type` обязательны; `media_type` — ключ из 14;
  `status` — ключ из 5, по умолчанию `planned`.
- `201` — запись создана; `200` — тайтл уже был в списке, статус обновлён.
  Тело — `TrackingItem` (с посчитанным `bonus`).
- `404` — строки `media_items` с такой парой нет.
- `422` с `fields` — пустые/неизвестные значения или `media_type` не совпадает
  с типом сохранённого тайтла. Отсутствующие в теле поля ловит serde: тоже
  `422 validation`, но без `fields`.
- Ошибки: `400 invalid_json`, `401`.

## `GET /api/v1/media/{provider}/{external_id}/episodes`

Каталог эпизодов аниме (ключ хранения — MAL id, независимо от провайдера
тайтла). Если строк в БД нет — синтетические строки `1..N` из
`media.episodes` (для провайдеров `mal`, `shikimori`, `anilist`). Внешних
запросов ручка не делает.

```json
{
  "items": [
    {"episode_number": 1, "title_en": "…", "title_ru": null, "title_jp": null,
     "air_date": "2002-10-03", "duration_minutes": 23, "watched": true}
  ],
  "watched": 2,
  "total": 220
}
```

- `watched` — максимальный просмотренный номер (0 = ничего).
- Ошибки: `401`; `400 invalid_path`.

## `POST /api/v1/media/{provider}/{external_id}/episodes/{number}/watched`

Тело: `{"watched": true}`. Bulk-fill: `watched=true` для N отмечает
`1..N`, `false` снимает `N..max`. После переключения `tracking_entries.progress`
синхронизируется с максимальным просмотренным.

Ответ `200`:

```json
{"episode": { …EpisodeDto… }, "watched": 2, "progress": 2}
```

- `progress` — прогресс записи трекинга после синхронизации; `null`, если тайтл
  не отслеживается.
- `422` с `fields.number` — номер не положительное целое; `404` — нет MAL id
  (нет каталога эпизодов) или эпизод не найден; `401`.

## `GET /api/v1/media/{provider}/{external_id}/chapters`

Список глав тайтла с отметками чтения.

```json
{
  "items": [
    {"chapter_number": 100, "volume": 1, "title_en": "…", "title_ru": null,
     "release_date": null, "read": true, "is_bonus": false, "label": null,
     "display": "1"}
  ],
  "read": 1,
  "main_total": 40,
  "bonus_total": 3,
  "progress": 1
}
```

- `chapter_number` — ключ хранения (основные главы в шкале ×100: `100` = глава
  1; бонусные строки имеют отрицательный ключ). `display` — готовая подпись
  (`1`, `10.5`).
- `read` — максимальная прочитанная основная глава (0 = ничего); бонусные
  строки в знаменатель не входят.
- `main_total`/`bonus_total` — число строк в списке; `progress` — прогресс
  записи трекинга (`null`, если не отслеживается).
- Ошибки: `401`.

## `POST /api/v1/media/{provider}/{external_id}/chapters/{number}/read`

Тело: `{"read": true}`; `number` — тот же `chapter_number`, что в списке
(включая отрицательные ключи бонусных строк). Bulk-fill: `true` для N отмечает
основные `<= N` (для бонусной строки — бонусные `<= N`), `false` снимает
`N..max`. Прогресс трекинга синхронизируется с максимальной прочитанной главой.

Ответ `200`: `{"chapter": { …ChapterDto… }, "read": 2, "progress": 2}`.
`progress` — `null`, если тайтл не отслеживается.

- `422` с `fields.number` — не целое; `404` — главы нет; `401`.

## `GET /api/v1/calendar?year=&month=&family=`

Календарь релизов на месяц. `year`/`month` по умолчанию — текущие (UTC);
`month` — `1..=12`, `year` — `1970..=2100`, `family` — известный ключ
семейства жанров (`anime`, `movie`, …) или пусто = «все». Нарушение — `422`
с `fields`.

```json
{
  "year": 2026,
  "month": 12,
  "family": "anime",
  "tabs": [{"key": "anime", "label": "Аниме", "count": 12, "active": true}],
  "weeks": [
    {"label": "1 — 7 декабря", "events": [
      {"provider": "shikimori", "external_id": "20", "media_type": "anime",
       "title": "Naruto", "poster_url": "https://example.com/poster.jpg", "date": "2026-12-02",
       "kind": "episode", "season_number": 1, "episode_number": 5,
       "label": "S1 E5", "family": "anime", "is_past": true}
    ]}
  ],
  "year_section": [],
  "year_section_title": "",
  "is_empty": false
}
```

- `kind`: `episode` или `premiere`; у премьеры `season_number`/`episode_number`
  — `null`, `date` — дата премьеры или `null` (секция «в течение года»).
- Ручка читает сохранённые строки `release_schedule` и внешних запросов не
  делает.
- Ошибки: `401`; `422` с `fields`; `400 invalid_query`.

## `GET /api/v1/stats`

```json
{
  "overview": {
    "total_titles": 24, "completed_count": 12, "completion_rate": 0.5,
    "top_category": "anime",
    "status_counts": [{"status": "completed", "count": 12, "percentage": 50}]
  },
  "activity": [{"date": "2026-12-13", "count": 4}],
  "activity_total": 120,
  "activity_year": 2026,
  "progress": [
    {"id": "…", "title": "Naruto", "progress": 3, "episodes": 220,
     "status": "in_progress", "percentage": 1}
  ]
}
```

- `activity` — только дни хотя бы с одним действием, по возрастанию даты (без
  дозаполнения пропусков).
- `percentage` в `status_counts` — доля от `total_titles` (целые проценты).
- Ошибки: `401`.

## `GET /api/v1/settings`

```json
{"username": "alice", "email": "alice@example.com",
 "default_search_type": "movie", "telegram_chat_id": null,
 "telegram_notifications_enabled": false}
```

- `default_search_type` **отсутствует**, если не выбран.

## `PATCH /api/v1/settings`

Тело: `{"username"?, "email"?, "default_search_type"?}`. Любое поле можно
опустить; `"default_search_type": ""` сбрасывает выбор.

- `username` — непустой, ≤ 50 символов; `email` — непустой, содержит `@`,
  ≤ 255 символов; `default_search_type` — ключ из 14 или `""`.
- `200` + актуальный профиль. `422` с `fields`: пустые значения, неизвестный
  тип; занятое имя/почта — конфликт уникальности, ошибка вешается на поле
  (`username` или `email`).
- Ошибки: `400 invalid_json`, `401`.

## `POST /api/v1/settings/password`

Тело: `{"current_password": "…", "new_password": "…"}`.

- `new_password` — не короче 6 символов; `current_password` проверяется по хешу.
- `204` без тела: хеш обновлён, все **другие** сессии пользователя удалены,
  текущая cookie продолжает работать.
- Неверный текущий пароль — `422 fields.current_password` (не `401`: клиент
  трактует 401 как истёкшую сессию и разлогинил бы пользователя). Короткий
  новый — `422 fields.new_password`.
- Ошибки: `400 invalid_json`, `401`.

## `POST /api/v1/settings/telegram`

Тело: `{"chat_id": "123456"}` (`-100777` для групп, `""` — выключить).

- `200` + профиль; `telegram_notifications_enabled` включается ровно при
  непустом id, `chat_id: ""` сохраняет `null` и выключает уведомления.
- `422 fields.chat_id` — не число и не пусто.
- Ошибки: `400 invalid_json`, `401`.

## `POST /api/v1/tracking/manual`

Ручное добавление тайтла. Тело: `{title, media_type, status?, description?,
poster_url?, year?, episodes?, chapters?, volumes?, pages?, runtime_minutes?,
playtime_hours?}`.

- `title` непустой (≤ 500); `media_type` — ключ из 14; `status` по умолчанию
  `planned`; числа не отрицательные. Нарушение — `422` с `fields`.
- Метрики, не относящиеся к выбранному типу, **отбрасываются**: `episodes` у
  `book` не сохранится.
- `201` + `TrackingItem` (`provider: "manual"`, `external_id` — UUID).
- `409 conflict` — тайтл с таким названием и типом уже есть; в `message`
  указан `provider/external_id` существующего.
- Ошибки: `400 invalid_json`, `401`.

## `DELETE /api/v1/account`

Тело: `{"password": "текущий пароль"}`. Необратимо: удаляются
`activity_log`, `tracking_entries`, `sessions`, `users` одной транзакцией.

- `204` + `Set-Cookie: session_id=; … Max-Age=0`.
- Неверный пароль — `422 fields.password` (не `401`).
- Ошибки: `400 invalid_json`, `401`.

## `POST /api/v1/settings/telegram/test`

- `202 {"sent": true}` — тестовое сообщение принято Telegram.
- `422 fields.chat_id` — chat id не сохранён.
- `502 upstream_error` — Telegram отклонил отправку.
- Ошибки: `401`.

## `GET /api/v1/media/tmdb/{external_id}/seasons`

Сезоны сериала по сохранённым в БД эпизодам. `provider` обязан быть `tmdb`,
иначе `422 fields.provider`.

```json
{"items": [{"season_number": 1, "name": "Сезон 1", "episode_count": 10,
            "watched_count": 4, "all_watched": false}]}
```

Спецматериалы (`season_number: 0`) — в конце списка. Ошибки: `401`,
`422 fields.provider`, `400 invalid_path`.

## `GET /api/v1/media/tmdb/{external_id}/seasons/{season}/episodes`

```json
{"season_number": 1, "total": 10, "items": [
  {"season_number": 1, "episode_number": 1, "title": "…", "overview": "…",
   "still_path": "/abc.jpg", "air_date": "2024-01-01",
   "duration_minutes": 50, "watched": true}
]}
```

- `still_path` — сырой путь к кадру из сохранённой строки (`/abc.jpg`) или
  `null`; сервер картинки не проксирует.
- `422 fields.season` — сезон не неотрицательное целое; `401`.

## `POST /api/v1/media/tmdb/{external_id}/seasons/{season}/watched`

Тело: `{"watched": true}` — отметить/снять весь сезон. Ответ `200`:

```json
{"season": {"season_number": 1, "name": "Сезон 1", "episode_count": 10,
            "watched_count": 10, "all_watched": true},
 "watched": 10, "progress": 10}
```

`watched` — всего просмотренных эпизодов по всем сезонам; `progress` —
прогресс записи трекинга после синхронизации (`null`, если не отслеживается).
`422 fields.season`, `422 fields.provider`, `400 invalid_json`, `401`.

## `POST /api/v1/media/tmdb/{external_id}/seasons/{season}/episodes/{episode}/watched`

Тело: `{"watched": bool}`. Bulk-fill, как у MAL-эпизодов:
`watched: true` для эпизода N отмечает `1..N` сезона; `false` снимает `N..max`.

Ответ `200`: `{"episode": {…TmdbEpisode…}, "season": {…Season…}, "watched":
2, "progress": 2}`.

- `422 fields.episode` — эпизод не положительное целое; `404` — эпизода нет;
  `401`.

## Ограничения

CSRF-токена нет (расчёт на `SameSite=Lax` и same-origin). Сессия фиксированная,
30 дней, без продления. Rate limit считается в памяти процесса, то есть
умножается на число реплик. `user_agent`/`ip` сессии сохраняются, но не
используются для привязки.
