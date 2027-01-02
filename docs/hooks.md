# Command Hooks and Launch Holds

Command hooks let the PC owner run local programs when host events happen (separate from outbound HTTP [webhooks](webhooks.md)). A hook with `"hold": true` pauses a game start until the program ends, up to its time limit (**30 s default, 60 s max**), then starts the game anyway and adds a warning in the PC's console.

## Configuration (`hooks.json`)

Edit `hooks.json` directly in the host profile directory on the PC itself (never through the web console, API, MCP, or a restored backup). On Windows it is listed in `private_files` and locked to `SYSTEM` and `Administrators` at host start or setup; on Linux both the profile folder and `hooks.json` must be owned by the host user and not writable by others. Missing, linked, oversized (> 64 KiB), or invalid files disable hooks safely.

- **`name`**: short label shown in logs and warnings (never the program path or arguments).
- **`id`**: optional stable identifier for debounce tracking and fallback display name.
- **`on`**: exact emitted event name ([webhook events](webhooks.md) plus `game.launching`) or a `domain.*` wildcard.
- **`run`**: JSON array `[program, ...args]` using a **full local path** (no shell, no `cmd.exe`, no network/device paths, no trailing dots/spaces, no alternate data streams, no `.bat`/`.cmd` — name the interpreter executable directly).
- **`hold`**: `true` only on `game.launching`. Ignores `debounce_ms`. Waits outside `launch_transition`, so other devices' launches and reconnects do not block. Disconnecting or cancelling the launch ends the wait at once. (Showing hold progress/skip UI in Nightjar is planned with the "getting ready" screen and is not present yet.)
- **`timeout_s`**: per-hook timeout (`1–60` for holds, default `30`; `1–600` for observers, default `30`).
- **`debounce_ms`**: minimum gap between observer runs (default `0`).
- **`filter`**: optional exact match on `client` or `app`.

Every hook runs **without administrator rights** as the signed-in player (never `LocalSystem` on Windows) with its working folder set to the executable's own folder (where accessible). Event data arrives only via sanitized `RL_EVENT_*` environment variables (leaf values capped at 4 KiB; `RL_EVENT_JSON` capped at 16 KiB) and full JSON on standard input where pipes are available.

## Safety

- Hooks run inside a process group (Linux) or a no-breakaway kill-on-close job object (Windows).
- On timeout, cancel, or host shutdown, hooks are terminated (and observer threads joined on shutdown).
- Failed, refused, timed-out, or recursive holds **fail open** so a broken program never blocks a launch indefinitely.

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
      "hold": true,
      "timeout_s": 8
    }
  ]
}
```

### 2. Run a PowerShell script on session events (no shell, no `.bat`/`.cmd`)

```json
{
  "hooks": [
    {
      "name": "Session notifier",
      "id": "session-notify",
      "on": "session.*",
      "run": ["C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", "-NoProfile", "-File", "C:\\Tools\\notify.ps1"],
      "debounce_ms": 500
    }
  ]
}
```
