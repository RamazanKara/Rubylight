# Events, Command Hooks, and Launch Holds

Command hooks let the PC owner run local programs when host lifecycle events happen (separate from outbound HTTP [webhooks](webhooks.md)). A hook with `"hold": true` can hold a game start until the program finishes, up to a shared time limit (**10 s default, 60 s max**).

## Configuration (`hooks.json`)

Edit `hooks.json` directly in the host profile directory on the PC itself (never through the web console, API, MCP, or a restored backup). On Windows it is listed in `private_files` and locked to `SYSTEM` and `Administrators`; on Linux it must be owned by the host user and not writable by others. Missing, linked, oversized (> 64 KiB), or invalid files disable hooks safely.

- **`name`**: short label shown in logs, support bundles, and on the player's screen (never the command path or arguments).
- **`id`**: optional stable identifier for debounce tracking and fallback display name.
- **`on`**: exact event name (all [webhook events](webhooks.md) plus `game.launching`, `stream.started`, `stream.ended`, `host.sleeping`, `host.waking`, `display.disturbed`, `display.recovered`, `access.*`, `console.switching`) or a `domain.*` wildcard.
- **`run`**: JSON array `[program, ...args]` using a **full absolute local path** (no shell, no `cmd.exe`, no UNC paths, no `.bat`/`.cmd` — name the interpreter executable directly).
- **`hold`**: `true` only on `game.launching` or `host.sleeping` (currently wired for `game.launching`). Ignores `debounce_ms`. The launching player sees the waiting reason and can dismiss it to continue without waiting.
- **`reason`**: short plain message shown on the launching player's screen while held.
- **`timeout_s`**: per-hook timeout (`1–60` for holds, default `10`; `1–600` for observers, default `30`).
- **`debounce_ms`**: minimum gap between observer runs (default `0`).
- **`filter`**: optional exact match on `client` or `app`.

Every hook runs **without administrator rights** as the signed-in player (never `LocalSystem` on Windows) with its working folder set to the executable's own folder. Event data arrives only via sanitized `RL_EVENT_*` environment variables (leaf values capped at 4 KiB; `RL_EVENT_JSON` capped at 16 KiB) and full JSON on standard input where pipes are available.

## Safety and Failure Behavior

- Hooks run inside a process group (Linux) or a no-breakaway kill-on-close job object (Windows).
- On timeout, cancel, or host shutdown, hooks are terminated (and observer threads joined on shutdown).
- Failed, refused, timed-out, or recursive holds **fail open** so a broken program never blocks a launch indefinitely.
- Note: stock Moonlight's `/launch` HTTP request may time out after 10–30 s if a hold runs near the 60 s cap.

## Examples

### 1. Switch an AVR input before a game starts (with a launch hold)

```json
{
  "hooks": [
    {
      "name": "AVR switch",
      "id": "avr-switch",
      "on": "game.launching",
      "filter": { "client": "Living Room TV" },
      "run": ["/usr/local/bin/avr-switch", "--input", "game"],
      "reason": "Switching receiver to Game input",
      "hold": true,
      "timeout_s": 8
    }
  ]
}
```

### 2. Run a PowerShell script on stream start (no shell, no `.bat`/`.cmd`)

```json
{
  "hooks": [
    {
      "name": "Stream notifier",
      "id": "stream-notify",
      "on": "stream.*",
      "run": ["C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", "-NoProfile", "-File", "C:\\Tools\\notify.ps1"],
      "debounce_ms": 500
    }
  ]
}
```

> **Note:** An SSE event stream for external scripts (`/api/v1/events`) and `host.sleeping` delay locks are not yet wired.
