# Alerts

An alert rule says **when** to tell someone and **where** to send it. Rules live under
*Settings → Alerts* in the web UI, or `/api/0/projects/<org>/<project>/alert-rules/`.

## When

Any one of a rule's conditions fires it. Issue conditions, as Sentry's issue alerts have them:

| Condition | Fires when |
|---|---|
| `fatal` | the game crashes: a native crash, or any event with level `fatal` |
| `new_issue` | an issue is seen for the first time |
| `regression` | a resolved issue comes back, or an ignored one escalates |
| `escalating` | an ignored issue passes the condition it was ignored until |
| `frequency` | an issue gets more than `count` events within `window_minutes` |
| `users` | an issue hits more than `count` players within `window_minutes` |
| `percent_sessions` | an issue's events are more than `percent` % of the sessions within `window_minutes` (≤ 60; needs 50 sessions in the last hour, as Sentry) |

Metric conditions look at the whole project. They alert once when the value crosses the line
and once more when it recovers ("Resolved: …"; PagerDuty incidents are resolved too), checked
on new data and every minute:

| Condition | Fires when |
|---|---|
| `crash_free_drop` | crash-free sessions of a release fall below `threshold` % (at least `min_sessions` in `window_minutes`) |
| `crash_free_users_drop` | crash-free players of a release fall below `threshold` % |
| `error_count` | the project gets more than `count` errors within `window_minutes` |
| `user_count` | more than `count` players hit an error within `window_minutes` |

Filters narrow issue alerts down; every one must hold:

```json
"filters": {
  "environment": ["demo", "production"], "level": ["fatal", "error"], "priority": ["high"],
  "age": {"newer_than_minutes": 1440}, "min_events": 10, "assigned": "unassigned",
  "latest_release": true,
  "tags": [{"key": "os.name", "match": "eq", "value": "Windows"}],
  "attributes": [{"attribute": "stacktrace.module", "match": "sw", "value": "Inventory"}]
}
```

`assigned` is `unassigned`, `anyone` or `user:<id>`. Tag and attribute matches use Sentry's match
types (`eq`, `ne`, `co`, `nc`, `sw`, `nsw`, `ew`, `new`, `in`, `nin`, `is`, `ns`) and ignore
case. Attributes: `exception.type`, `exception.value`, `message`, `stacktrace.module`,
`stacktrace.filename`, `stacktrace.abs_path`, `stacktrace.package`, `error.handled`,
`error.unhandled`, `platform`, `environment`, `sdk.name`, `user.id`, `type`. Metric conditions
take `environment` and `level` only.

A rule sends **one message per event**, naming every condition that matched ("Crash · New issue"),
and fires at most once per issue and condition every `frequency_minutes` (default 30).

## Where

| Channel | Action | Where to get it |
|---|---|---|
| Email | `{"type": "email", "to": ["oncall@example.com"]}` | Needs `FLIGHTBOX_SMTP_URL` on the server (below) |
| Discord | `{"type": "discord", "webhook_url": "…"}` | Channel settings → Integrations → Webhooks |
| Slack | `{"type": "slack", "webhook_url": "…"}` | A Slack app with Incoming Webhooks |
| Microsoft Teams | `{"type": "msteams", "webhook_url": "…"}` | Channel → Workflows → "Post to a channel when a webhook request is received" |
| Google Chat | `{"type": "googlechat", "webhook_url": "…"}` | Space → Apps & integrations → Webhooks |
| Mattermost | `{"type": "mattermost", "webhook_url": "…"}` | Integrations → Incoming Webhooks (Rocket.Chat's Slack-compatible hooks work too) |
| Telegram | `{"type": "telegram", "bot_token": "…", "chat_id": "…"}` | A bot from @BotFather, added to the group |
| PagerDuty | `{"type": "pagerduty", "routing_key": "…", "severity": "default"}` | Service → Integrations → Events API V2 → Integration Key |
| Your server | `{"type": "webhook", "url": "…", "secret": "…", "headers": {…}}` | See below |

A rule can send to several places. **Test** in the UI (or `POST …/alert-rules/<id>/test/`) sends
a sample to each and reports what every destination answered. Every delivery, real or test, is
kept in the rule's log (`GET …/alert-rules/<id>/deliveries/`, last 50): channel, host, HTTP
status, error and number of attempts. Network errors, `429` and `5xx` are retried up to three
times, honouring `Retry-After`.

## Email

Set the SMTP server once, in the environment:

```sh
FLIGHTBOX_SMTP_URL=smtps://user:password@smtp.example.com:465        # TLS
FLIGHTBOX_SMTP_URL=smtp://user:password@smtp.example.com:587?tls=required   # STARTTLS
FLIGHTBOX_SMTP_FROM="flightbox <alerts@example.com>"
```

Each address gets its own message (plain text and HTML) with the issue, where it happened, its
counts and a link. Up to 20 addresses per action.

## PagerDuty

The trigger has the shape Sentry's PagerDuty integration sends: severity from the event level
(`fatal` → critical, `error` → error, `warning` → warning, `info`/`debug` → info) unless the
action fixes one, and the issue's short id as `dedup_key`, so repeats of one issue add to one
incident instead of opening new ones. Crash-free rate alerts are critical.

## Webhooks to your own server

flightbox POSTs JSON in the shape Sentry's integration platform uses, with the same headers, so a
receiver written for Sentry webhooks (or a tool that has one, such as n8n or Zapier) works with
it.

```http
POST /your/endpoint
Content-Type: application/json
Request-ID: 4f0c…
Sentry-Hook-Resource: event_alert
Sentry-Hook-Timestamp: 1795872000
Sentry-Hook-Signature: 9c1e…   (hex HMAC-SHA256 of the raw body, keyed with the secret)
User-Agent: flightbox/0.1.0
```

```json
{
  "action": "triggered",
  "installation": {"uuid": "flightbox-rule-3"},
  "actor": {"type": "application", "id": "flightbox", "name": "flightbox"},
  "data": {
    "triggered_rule": "Crashes",
    "reason": "Crash · New issue",
    "conditions": ["fatal", "new_issue"],
    "event": {
      "event_id": "abd9620afedd40608dc11bb0773766fd",
      "title": "EXCEPTION_ACCESS_VIOLATION / 0x6fffff3fcf77",
      "culprit": "mono_jit_runtime_invoke (mini-runtime.c)",
      "level": "fatal",
      "is_crash": true,
      "environment": "production",
      "release": "my-game@1.2.0",
      "issue_id": "8",
      "short_id": "MY-GAME-8",
      "count": 12,
      "user_count": 9,
      "project": "my-game",
      "organization": "my-studio",
      "issue_url": "https://crash.example.com/my-studio/my-game/issues/8",
      "web_url": "https://crash.example.com/my-studio/my-game/issues/8?event=abd96…",
      "url": "https://crash.example.com/api/0/projects/my-studio/my-game/events/abd96…/"
    }
  }
}
```

A crash-free drop is `Sentry-Hook-Resource: metric_alert` with `"action": "critical"` and
`data.metric_alert` (`metric`, `threshold`, `value`, `sessions`, `crashed`, `release`,
`environment`), `data.description_title`, `data.description_text` and `data.web_url`.

Leave the secret empty when creating the rule and flightbox generates one; it is shown when you
edit the rule. Extra headers (an API key for your endpoint, say) are sent as given.

### Verifying the signature

Compute HMAC-SHA256 over the **raw** request body with the secret and compare it to
`Sentry-Hook-Signature` in constant time.

```python
import hashlib, hmac

def verify(secret: str, body: bytes, signature: str) -> bool:
    expected = hmac.new(secret.encode(), body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, signature)
```

```js
import { createHmac, timingSafeEqual } from 'node:crypto';

function verify(secret, rawBody, signature) {
  const expected = createHmac('sha256', secret).update(rawBody).digest('hex');
  return expected.length === signature.length && timingSafeEqual(Buffer.from(expected), Buffer.from(signature));
}
```

Answer with any `2xx` status. Anything else is logged as a failed delivery.
