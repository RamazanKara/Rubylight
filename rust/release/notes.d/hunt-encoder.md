# Changing the picture during a stream
- **A resolution or frame rate that doesn't work no longer ends the stream.** When the graphics card took a new one but never returned a picture, the picture froze and the stream ended after 20 seconds. It now goes back to the one that worked.
- **More frame rates with Max encode resolution.** With a smaller encode resolution set on the PC, a stream could only change to frame rates the graphics card manages at the display's full size. Now the smaller picture counts.
- **The bitrate you see is the one that runs.** When you asked an AMD or NVIDIA card for more than it takes, Nightjar was told that it runs at all of it. It now shows the real one and says why.
- A second fullscreen game can recover from a frozen picture even when the previous game could not switch capture methods.
- A virtual display that delivers no picture now leaves time for Windows Graphics Capture to start. A busy graphics card is less likely to leave a static desktop one picture behind.
- The PC mouse pointer stays hidden in controller-only co-op windows.
- After an AMD encoder skips a picture, playback resumes at a keyframe to avoid showing damaged frames.
- A stalled NVIDIA encoder can no longer hold up reconnecting indefinitely while its output thread stops.
- PyroWave updates the brightness of a still picture when the HDR display's peak brightness changes.
