# Network, pairing and invites
- **A friend gets what your invite promises.** When you let in someone who came by an invite, they got the default rights for guests, so an invite with keyboard and mouse gave a controller only. **Let in** now gives what the invite says, and the console shows it before you answer.
- **A friend who pairs properly stays.** A device that first came by an invite was removed when the invite's time ended, even after you had paired it with a PIN. It now stays, with the rights of that pairing.
- **Invites from outside work with older Nightjar versions again.** The PC refused them because the friend wasn't on its own network.
- **Open the console under your PC's name.** Signing in failed under a name from your router or VPN, such as `my-pc.fritz.box`, `my-pc.lan` or `my-pc.my-tailnet.ts.net`, and at the PC's public IPv6 address, with "request origin is not allowed". On your own network and over Tailscale it now works, and under any other name the console says which address to open.
- **Stream in the browser over IPv6 at home.** A browser on your network with a public IPv6 address could sign in to the console, but not stream.
- **Copied files from OneDrive reach your device.** Files and folders copied from OneDrive were left out without a word. A OneDrive picture works as the privacy poster too.
- **Clipboard warnings stay visible.** When something you copied on the PC did not reach the device, the warning under the stream disappeared at once. It now stays until a later copy goes through, and copied files that can't be sent say why.
- **Play over the internet names wrong clocks.** When the clocks of the PC and the device were more than two minutes apart, connecting failed without a reason. The console and the log now say so.
- **A wrong clock no longer costs the PC its certificate.** When the PC started with its clock set to the past, Rubylight replaced the console's certificate, and browsers warned again.
