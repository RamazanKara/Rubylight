# AI troubleshooting

[Rubylight docs](README.md) › [Troubleshooting](README.md#troubleshooting) · [MCP computer use](mcp-computer-use.md) · [Privacy](privacy.md)

Tell your AI assistant "my stream stutters on the TV" and it can look at the measurements, name the cause and suggest a setting. It is off until you turn it on, and you allow each access yourself.

## Set it up

1. In the console, open **All settings → Advanced → AI troubleshooting** and turn on **Let an AI assistant find stream problems**. In Nightjar on a computer it is under **Settings → Advanced**.
2. Add it to your assistant's MCP settings. The console has the configuration to copy. On the PC with Rubylight it is:

   ```json
   {
     "mcpServers": {
       "rubylight-troubleshoot": {
         "command": "C:\\Program Files\\Rubylight\\rubylight-mcp.exe",
         "args": ["--troubleshoot"]
       }
     }
   }
   ```

3. Optional: give the assistant the [skill](skills/rubylight-troubleshoot/SKILL.md). It teaches how to find the cause of the ten most common problems. For Claude Code, copy the folder `rubylight-troubleshoot` to `.claude/skills/` in your home folder. Other assistants take the file as instructions.
4. Describe the problem. The assistant asks for access, and the console shows who asks and why. Click **Allow for one hour** or **Don't allow**.
5. If it needs the log, or you want it to suggest settings, turn that on under **Has access**: **Let it read the log**, **Let it suggest settings**. Both are off at the start of every access and end with it.

`rubylight-mcp` comes with Rubylight's installer. Nightjar does not bring it: on a computer without Rubylight, build it from this repository with `python3 tools/mcp.py build --release` and use the path that command prints. For Nightjar the arguments are `"args": ["--troubleshoot", "--target", "nightjar"]`.

The assistant must run on the same computer as the Rubylight or Nightjar it asks. `--target host` or `--target nightjar` picks one when both run there.

## What it can and cannot do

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
- **You see it.** The console lists what was read and when, Nightjar what was read and how often. While an assistant waits or has access, every page of the console says so.

It is separate from [MCP computer use](mcp-computer-use.md), where an assistant sees the screen and controls the PC. Turning on one does not turn on the other. While an assistant controls the PC's mouse through Rubylight, and for ten seconds after, **Allow** and **Apply** are refused. One that controls the mouse in another way, for example through a stream from another device, is not recognized: don't leave a signed-in console open for it.

## What the answers mean

The PC measures everything from the game to its last packet, and the losses that the device reports. It cannot measure how the device decodes and shows a picture. Nightjar can, for the stream it is showing. Ask there when the PC's part is clean. Values that nobody measured are `null` or listed under `not_measured`.

## Tools

`rubylight-mcp --troubleshoot` serves only these, over stdio.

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
