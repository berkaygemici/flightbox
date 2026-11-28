# flightbox

A small, self-hosted crash and error collector for Unity games. It accepts the stock Sentry SDKs
(Sentry Unity, `sentry-cli`) as they are, resolves native crashes (minidumps) and Mono C# stack
traces down to file and line, and is designed to run on a single small machine.

> Status: early, no code yet.

Not affiliated with or endorsed by Sentry. It speaks Sentry's open SDK protocol.
