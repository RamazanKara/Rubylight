# AI assistant

[Rubylight docs](README.md) › [Troubleshooting](README.md#troubleshooting) · [Privacy](privacy.md) · [Developer reference](mcp-computer-use.md)

Ask “Why does my stream stutter?” to check performance. To have an assistant fill in a form, ask for screen control instead. **Allow requests** is off by default. Turning it on lets the assistant ask. You decide what it can do each time, for up to one hour.

## Set it up

1. On the same computer as the assistant, open **All settings → AI assistant** in the Rubylight console, or **Settings → AI assistant** in Nightjar for Windows, Linux or Mac. Use Rubylight to check the host, or Nightjar to check the receiving computer or control its current stream.
2. Turn on **Allow requests**. The change saves immediately. Both desktop installations include their own helper. If it is missing, repair the installation and choose **Retry**.
3. Remove any older entries for this app in the assistant’s MCP settings. Pick **Cursor** or **VS Code** and confirm the installation there. For **Claude Code** or **Codex**, copy the command and run it on this computer. Use **Other** only for an assistant with a command field. Each command names one installation, even when both apps are running.
4. Ask a question. **Connected · No access yet** means the assistant can ask. Choose **Review** if you are on a different page. Read the question and check the target. The quoted name and reason come from the assistant itself.
5. Choose **Allow for one hour** or **Don’t allow**. Escape refuses. Unanswered requests expire after five minutes. A different task that needs the other kind of access requires ending the first session and answering a new question.

The optional [troubleshooting skill](skills/rubylight-troubleshoot/SKILL.md) helps interpret measurements. You can remove the connection in your assistant’s MCP settings at any time.

## What it can and cannot do

**Read stream measurements** gives the assistant the following access. Check **Activity** to see what it used. Select **End access** at any time.

| It can, for one hour | It cannot |
| --- | --- |
| Read the running stream's and the last streams' measurements | See the screen or a game's picture |
| Read encoder, graphics card, displays, warnings and streaming settings | Type, click, or read the clipboard |
| Only after **Let it read the log**: read the log and known problems found in it | Change a setting, start or stop a stream |
| Only after **Let it suggest settings**: suggest up to five settings at once, from a fixed list | Suggest permissions, encryption, ports, commands or folders |

- **Suggestions.** You see the old and the new value and the assistant's reason. **Apply** saves it, **Undo** takes it back as long as you have not changed the setting since. A change counts from the next stream. Rubylight and Nightjar forget old suggestions when they restart; the settings stay as they are.
- **Names stay here.** Devices and games are called `device-2` or `app-3`. Before an answer leaves, PINs, tokens, addresses, paths and the names Rubylight knows are taken out of every text, and window titles and program names out of the log. From the log, only lines about the picture, the sound and the connection keep their words; of the others the assistant sees the time and the part of Rubylight. Nightjar gives out only its own sentences about these, with their figures, and counts the other lines. The console shows you which device is which. A filter over free text such as a log cannot promise to know every name, so read what the assistant quotes before you share it.
- **Your assistant's provider sees the answers.** Rubylight sends nothing to the internet for this. The assistant reads the answers on your computer and usually passes them to its own service.
- **Nothing listens on the network.** The connection is a pipe on this computer that only your own user account and Windows itself can open. The access key is made for each assistant session, is kept in memory and ends after an hour, when you click **End access**, or when you turn the switch off. The switch also closes the pipe at once, unless computer use needs it. A restored backup leaves the switches for AI assistants off.
- **You see it.** The console lists what was read and when, Nightjar what was read and how often. While an assistant waits or has access, every page of the console says so. Nightjar shows active access in its window title. You can switch apps or minimize Nightjar while the assistant reads measurements. Opening a PIN screen ends that access.

## Use a screen

The assistant can see the approved screen, click and type. It could open files or send messages. Pictures may go to its provider. Close private windows before allowing control. The combined assistant has no clipboard tools.

- **Rubylight** checks the separate display before using it. If you see **Use my signed-in desktop**, choosing it opens a second question about your own desktop. Confirm only if you intend to expose it for this session. A missing separate display never redirects control to your desktop. Earlier choices to require isolation or to use your own desktop are respected.
- **Nightjar** asks in the current stream. The assistant sees only that stream. Leaving the stream, losing focus or changing the approved target ends control.
- **Pause** or move the mouse to interrupt and release held keys and buttons. A new request is required. **Take over** or **Ctrl+Alt+Esc** stops control until you reset it. If the console shows a different shortcut, use that one. If it cannot be registered, restore the default or free the shortcut. Resetting never approves a request.
- **Stop all requests** by turning off **Allow requests**. Disconnecting or reaching the time limit also ends the current access. After control ends, wait ten seconds before allowing more access, granting extra rights or applying a suggestion. Keep signed-in consoles out of reach of other programs or devices controlling the mouse.

Rubylight shows a small notice on the PC with an **End** button. On Windows and Linux, another program running under your account can hide this notice. Access needs a desktop where that notice can stay visible. On Linux, the player can see the notice on the streamed desktop. A locked or headless desktop, an unsupported compositor or an ambiguous stream target may prevent access. See [Linux desktop requirements](linux-mcp.md).

## After an update

If both older switches were on, requests stay on. If only one was on, turn **Allow requests** on again when ready. Each session now requires a decision, even if you previously turned off approval. Stricter speed limits and longer pauses are retained. Restoring a backup never restores permission.

## What the answers mean

The PC measures everything from the game to its last packet, and the losses that the device reports. It cannot measure how the device decodes and shows a picture. Nightjar can, for the stream it is showing. Ask there when the PC's part is clean. Values that nobody measured are `null` or listed under `not_measured`.

## Tools

The combined registration uses `rubylight-mcp --assistant --target host` or `--target nightjar` over standard input and output. It adds `request_control`, `control_status`, `release_control` and the approved screen tools to the tools below. Older `--troubleshoot` registrations keep only the tools below. See the [developer reference](mcp-computer-use.md) for the separate control profile.

| Tool | Answer |
| --- | --- |
| `request_access`, `access_status` | Asks you, and says whether there is access |
| `stream_doctor` | Likely causes with their numbers, what to do, at most one setting for each, and what was not measured |
| `stream_watch` | The running streams, one reading a second |
| `recent_streams` | Ended streams with their timing. Only the PC keeps them, not Nightjar |
| `overview` | Version, encoder, graphics cards, displays, warnings, devices by mark |
| `read_logs` | With its right: known problems in the log and its last lines |
| `read_settings` | The settings it may suggest, with value, default and choices |
| `propose_settings`, `proposal_status` | With its right: suggests a change, and says what became of it |

The wire format is `McpOp::Assist` in [`mcp_ipc/assist.rs`](../client/protocol/native-api/src/mcp_ipc/assist.rs).
