# Linux host computer use

Follow the [AI assistant guide](ai-troubleshooting.md#set-it-up). Linux cannot verify an isolated spectator display. If the console offers **Use my signed-in desktop**, read and confirm the separate question for this session. A saved requirement for an isolated display blocks desktop control.

The access notice requires a native X11 session or a Wayland compositor with layer-shell support. During a single desktop stream, the notice appears on that desktop for both measurement access and control. The player may see it in the stream. Rubylight refuses access if it cannot identify that output, if only a window is streamed or if several streams are running. Changing the output ends access.

Use an active, unlocked graphical login managed by logind. The host needs read access to
the PC's physical keyboards, pointing devices and touch screens through evdev. Physical
input or input from a streaming client takes priority. Press **Ctrl+Alt+Esc** to stop
control immediately, or use your configured panic shortcut. Loss of input monitoring
revokes control.

- Mouse and keyboard control use uinput or the compositor's virtual input protocols.
- Screenshots require direct access to the selected Wayland output through a supported
  screen-copy protocol, Mutter or KWin. The host never opens a portal chooser for MCP.
- Clipboard access needs Wayland data control. Desktops without it, including GNOME,
  can still offer other operations.
- A headless gamescope session does not allow access to the signed-in desktop.

See [MCP computer use](mcp-computer-use.md) for the local socket, approval flow and
developer diagnostics.
