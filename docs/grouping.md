# Issue grouping

Events become one issue when they share a grouping hash. flightbox computes it the way Sentry's
`newstyle` strategy does: the in-app frames of the stack (module and function), falling back to
all frames, then to the exception type and value, then to the message. Sentry's own stack trace
rules decide which frames are in-app and which take part. An SDK `fingerprint` replaces the hash;
`{{ default }}` inside it keeps the normal grouping and splits it further.

Each project can add its own rules, in Sentry's syntax, under **Settings → Issue grouping** or
through the project API (`PUT /api/0/projects/<org>/<project>/` with `fingerprintingRules` and
`groupingEnhancements`, the names Sentry uses). Rules that do not parse are refused with the
line number. They apply to events that arrive after saving.

## Fingerprint rules

```text
# Every socket error is one issue, whatever the stack
error.type:System.Net.Sockets.SocketException -> network-error

# Everything the inventory throws, named by the exception type
stack.module:Inventory -> inventory title="Inventory: {{ error.type }}"

# One issue per scene
error.type:System.NullReferenceException -> {{ default }}, {{ tags.scene }}
```

Matchers: `error.type`, `error.value`, `message` (also tests exception values), `stack.function`,
`stack.module`, `stack.abs_path`, `stack.package`, `app` (`yes`/`no`), `level`, `logger`,
`release`, `family`, `sdk`, `tags.<name>`; `!` negates; values are globs (`*`, `?`, `[...]`;
`**` crosses `/` in paths). All frame matchers of a rule must hold for the same frame. The first
rule that matches wins and replaces the SDK's fingerprint. Variables: `{{ default }}`,
`{{ error.type }}`, `{{ error.value }}`, `{{ message }}`, `{{ stack.function }}`,
`{{ stack.module }}`, `{{ stack.abs_path }}`, `{{ stack.package }}`, `{{ level }}`,
`{{ logger }}`, `{{ tags.<name> }}`. `title="…"` names the issue.

## Stack trace rules

```text
# Your own plugin code counts as yours
stack.module:MyStudio.* +app

# A wrapper every error passes through says nothing about the error
stack.function:ErrorReporter.Capture -group
```

They run after Sentry's built-in rules, so they win where both match. `+app`/`-app` set in-app,
`+group`/`-group` put a frame into or out of the grouping, `^` and `v` apply an action to the
frames above or below. The issue page's "Why these events are grouped" names the rule that
grouped an issue.
