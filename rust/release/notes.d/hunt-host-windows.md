# Faults found before the release: Windows
- **Your HDR stays on.** When a fullscreen game without HDR was open as a stream began or ended, the stream could switch off the HDR you had on in Windows.
- **What you set between two streams stays.** If your TV or monitor was off when a stream ended and you later changed its resolution, scale, rotation, HDR or colour profile, the next stream put back the older setting.
- **A turned monitor gets its resolution back.** When Windows could not turn the monitor back right after a stream, its earlier resolution was forgotten.
- **Playing together: no stuck mouse button.** Taking the mouse back at the moment a guest clicked could leave that button held down.
- **No stuck key when the virtual mouse goes away.** A key you let go of at that moment could stay pressed.
- **Old files go after an update.** A file that was still in use during an update stayed in the installation folder for good. It is now gone after the next restart of Windows.
- Games can still pick the stream's refresh rate when you set a slower custom rate for the virtual display.
- A second host can no longer switch the graphics card under another host's active virtual display.
- The local control bridge no longer wakes repeatedly while waiting for a connection. Reconnecting can proceed as soon as the old stream releases the display.
