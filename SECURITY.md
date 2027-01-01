# Security policy

## Supported versions

Security fixes go into the latest [release](https://github.com/RamazanKara/Rubylight/releases/latest) for Windows, Linux and Mac, and into the beta releases before it. Older releases don't get them, so please update before reporting.

## Reporting a vulnerability

Please don't open a public issue. Report it privately on GitHub: **Security → Report a vulnerability** on this repository, or go straight to [the private report form](https://github.com/RamazanKara/Rubylight/security/advisories/new).

Tell me what you found, the Rubylight version and system, how to reproduce it and what an attacker gains. The support bundle from the console helps (**Help → Download support bundle**): it takes out addresses, names and secrets, but look through it before you send it.

You'll usually hear back within a week. The fix ships in a release, then the advisory is published, with credit if you want it.

## Browser visits

`/work/`, `/play/` and `/guest/` share one HTTPS address, so script running on any of those pages can use the same browser storage and ask the saved visit key to sign.
If you click through a certificate warning, the page itself may have been replaced and the certificate fingerprint checked by its script cannot establish which PC you reached.

## Scope

In scope: the Rubylight host on Windows, Linux and Mac, meaning pairing, the console, the HTTP, RTSP and stream endpoints, Internet Play, updates, the installers and packages, the service and the virtual display driver.

Out of scope: problems that need a paired client or admin rights on the PC and give nothing beyond that, and denial of service from the local network. Rubylight is meant for your own network; don't open the console to the internet, and use [Internet Play or a VPN](docs/internet-play.md) to play away from home. Problems in a client or another host belong to that project; for Nightjar, see [its security policy](https://github.com/RamazanKara/nightjar/security/policy).
