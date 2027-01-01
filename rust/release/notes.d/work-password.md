# Windows
- **Setting Work up no longer needs a new sign-in.** Windows asks for your password once, in its own window, and Work opens right after that. A PIN is fine: after the next restart Work starts without asking. You click first, so no window opens over your game by itself, and Rubylight never sees the password.
- **Your devices say when the PC needs the password.** If you start Work from Nightjar before that, it tells you that somebody at the PC has to enter it, and where.
- **The Work page follows along.** It shows when Windows is waiting for you, and if a window was closed, nobody answered or the PC was locked, it says so and shows the button again. On a PC with Credential Guard it explains why Windows asks at every start.
- **Work copes with a busy PC.** If Windows takes long to sign in or to close the session that Rubylight checks, Work waits for it instead of staying off.
