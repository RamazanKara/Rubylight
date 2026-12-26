# Faults found before the release
- **No old picture after reconnecting.** When nothing moved on the virtual display, a stream you came back to showed an older picture until something moved.
- **Linux: Gamescope starts again after a crash.** When Rubylight ended unexpectedly and a program in Gamescope would not close, no Gamescope display started any more until you signed out. On the next launch, those programs get ten seconds to save and close before Rubylight forces them to quit.
- **Linux: Gamescope can use the full startup time.** A game could fail to start while Rubylight waited for the X display, even when the picture was ready.
