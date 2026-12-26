# Linux sound and picture
- **Linux captures the audio output you selected.** A disconnected device could send unrelated desktop sound. The stream stays silent until that device returns. You can also capture an output without changing the desktop default and choose whether to follow default changes.
- **Linux restores your audio choices after a session manager restart.** Ending a stream while the desktop audio service was restarting could lose your previous playback and microphone defaults.
- **Surround sound comes from the right speakers on Linux.** Some devices sent rear audio to the center speaker and subwoofer.
- **Small details survive a smaller stream.** Thin lines and colours could disappear when Linux scaled the desktop down with Vulkan.
- **Linux software H.264 can recover from packet loss with a smaller picture.** Compatible clients can use an older reference picture instead of waiting for a full keyframe.
- **The Vulkan frame limit works for games opened before Rubylight.** They could ignore the limit until you restarted the game.
- **Less background work on Linux.** Activity on another X11 monitor could make Rubylight copy an unchanged screen. It also checks less often while waiting for a window or an audio device.
