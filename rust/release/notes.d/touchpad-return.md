# Windows
- **The touchpad comes back after a driver restart.** If the gamepad driver restarted slowly during a stream (more than 3 seconds), the virtual touchpad gave up on it and stayed off until the next stream even after keyboard, mouse and controller returned. It now keeps waiting and retries with the same 60-second window as the keyboard and mouse.
