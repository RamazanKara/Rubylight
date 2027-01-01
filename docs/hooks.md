# Events, Command Hooks, and Launch Holds

Command hooks let the PC owner run local scripts when host lifecycle events happen (separate from outbound HTTP [webhooks](webhooks.md)). A hook with `"hold": true` can hold a game start (or sleep on Linux) until the script finishes, up to a shared time limit (**10 s default, 60 s max**).

## Configuration (`hooks.json`)

Place `hooks.json` in the host profile directory (protected so only Administrators/SYSTEM on Windows, or the host owner on Linux, can write it). Missing or invalid files disable hooks safely.

- **`on`**: exact event name (all [webhook events](webhooks.md) plus `game.launching`, `stream.started`, `stream.ended`, `host.sleeping`, `host.waking`, `display.disturbed`, `display.recovered`, `access.*`, `console.switching`) or a `domain.*` wildcard.
- **`run`**: command line to execute.
- **`shell`**: `false` by default (arguments split directly with no shell). Set `true` only if you need shell syntax.
- **`hold`**: `true` only on `game.launching` or `host.sleeping`. Ignores `debounce_ms`.
- **`reason`**: short plain message shown on the player's screen while held (e.g. `Waiting for avr-switch: Switching HDMI input`).
- **`timeout_s`**: per-hook timeout (`1–60` for holds, default `10`; `1–600` for observers, default `30`).
- **`debounce_ms`**: minimum gap between observer runs (default `0`).
- **`filter`**: optional exact match on `client`, `fingerprint` (case-insensitive), `app`, `preset`, or `profile`.
- **`elevated`**: Windows only; refused unless an administrator enables it at the PC with `butterpollo.exe hooks allow-elevated on`.

Every hook receives sanitized `RL_EVENT_*` environment variables (including `RL_EVENT_NAME`, `RL_EVENT_SEQ`, `RL_EVENT_JSON`, and flattened `RL_EVENT_DATA_*`). Control characters are stripped.

## Safety and Failure Behavior

- Hooks run as the signed-in user (never `LocalSystem` on Windows) inside a process group (Linux) or job object (Windows).
- On timeout or launch cancellation, the whole process group / job is ended.
- Failed, refused, timed-out, or recursive holds **fail open** so a broken script never locks the PC or blocks a launch indefinitely.
- Non-holding observer hooks run off-thread with a concurrency limit of 8.

## Examples

### 1. Switch an AVR input before a game starts (with a launch hold)

```json
{
  "hooks": [
    {
      "id": "avr-switch",
      "on": "game.launching",
      "filter": { "client": "Living Room TV" },
      "run": "/usr/local/bin/avr-switch --input game",
      "reason": "Switching receiver to Game input",
      "hold": true,
      "timeout_s": 8
    }
  ]
}
```

### 2. Log stream lifecycle events with debounce

```json
{
  "hooks": [
    {
      "id": "stream-log",
      "on": "stream.*",
      "run": "printf '%s %s\\n' \"$RL_EVENT_TIME_UNIX_MS\" \"$RL_EVENT_NAME\" >> \"$HOME/rubylight-events.log\"",
      "shell": true,
      "debounce_ms": 500
    }
  ]
}
```

> **Note:** An SSE event stream for external scripts (`/api/v1/events`) is planned separately and is not yet part of the web console API.
