# Controllers
- **Your controller comes back sooner after a driver restart.** If the driver behind the controller, keyboard and mouse restarted during a stream, Rubylight could in some cases keep the lost controller open itself, and Windows then waited until the stream was over. Now the host lets go, and they normally come back within seconds.
