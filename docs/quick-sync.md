# Intel Quick Sync

[Rubylight docs](README.md) › [Hardware matrix](hardware-matrix.md)

The host probes each codec on the selected Intel GPU. See the [hardware matrix](hardware-matrix.md) for validation status.

## Choose a GPU

Install the Intel graphics driver and select **Automatic** on an Intel-only PC. On a PC with AMD or NVIDIA graphics as well, Automatic keeps the existing AMD or NVIDIA preference. To use Intel explicitly, open **Settings → Picture → Encoder** and choose the Intel adapter under **Graphics card** and **Intel Quick Sync** under **Video encoder**. In a configuration file the encoder name is `qsv`. Imported profiles may also use `quicksync`.

A named encoder must match the GPU. Windows Graphics Capture can help when the display is connected to another GPU. Desktop Duplication needs the GPU that drives the requested display. The selected encoder must open successfully for the stream to start.

## Codec availability

Setup accepts Intel graphics. The host checks individual codec modes on the selected GPU. Start with H.264 in SDR, then test HEVC or AV1 as available. Quick Sync currently uses 4:2:0. For HDR, use PQ or HLG on a supported 10-bit codec. Quick Sync cannot add Dolby Vision metadata. A display's HDR support or a client's ability to decode a codec says nothing about whether the host can encode it.

The [Intel runtime matrix](https://github.com/intel/libvpl#hardware-support) lists the older Intel Media SDK GPU runtime and its newer VPL counterpart. [Intel's dispatcher guide](https://github.com/intel/libvpl/blob/main/doc/spec/source/programming_guide/VPL_prg_session.rst) describes Windows driver-store discovery. Rubylight checks the selected adapter’s [driver-published runtime locations](https://github.com/intel/libvpl/blob/main/libvpl/src/windows/mfx_driver_store_loader.cpp) and installed driver package before System32. It uses the [DXGI adapter index](https://github.com/intel/libvpl/blob/main/libvpl/src/mfx_dispatcher_vpl_lowlatency.cpp) and binds the session to the capture device. A missing file in System32 alone cannot establish that Quick Sync is unavailable. If a probe fails, check the selected adapter and update the Intel driver. Use the driver or application installer for runtime files.

Pictures stay in graphics memory. Rubylight converts a frame to NV12 or P010 on the GPU and copies it there into a texture that the Intel runtime reads.

A driver may refuse that when the encoder opens, with the first picture, with a later one or with a new bitrate. The same stream then goes on in the old way, starting with a keyframe: pictures go through main memory. After a refusal when the encoder opens, or a second failure with a picture, a bitrate or too little memory, they do so for that GPU, codec and bit depth until the host restarts. Each time the log has a warning with the reason. It also has one line for each encoder that made a picture, `Intel Quick Sync is encoding`, with `pictures`, `because`, the runtime and its API version.

Rubylight requires a complete output frame per submission. Drivers that require buffered input, return partial acceleration or change the requested format fail the probe. The driver must confirm a requested keyframe before Rubylight can use it to start or recover a stream. Rubylight checks the applied bitrate, frame rate, reference limit and low-delay settings. A new bitrate closes the encoder and opens it again on the same GPU, with the same checks. Intel's Reset function is not used for it: a driver for the UHD 620 accepted it, reported the new bitrate and went on at the old one. A new bitrate therefore starts with a keyframe. A higher one waits up to a second after the last change, a slightly higher one up to five; a clearly lower one never waits. A game slower than the stream gets no higher bitrate for its pictures. If the driver does not open at the new bitrate, the stream goes on at the one before, with a warning in the log. The line `Intel Quick Sync opened the encoder again for a new bitrate` has the bitrate asked for, the one applied and the time it took. H.264 has a lowest bitrate in Intel's runtime, which grows with size and frame rate: 2,148 Kbps at 1920x1080 and 60 fps, 8,531 Kbps at 3840x2160 and 60 fps. A stream that asks for less runs at that one.

## Recovery after a loss

In HEVC, a device that reports lost pictures gets a repair: the next picture is predicted from an older one the device still has. The host asks the encoder to keep up to three such pictures and names the reference for each picture. It reads every picture's header before sending it. If the encoder used another reference, or the header cannot be read, that picture is not sent: it is encoded again as a keyframe, with a warning in the log. After the second time this encoder answers every loss with a keyframe. If the encoder fails altogether while it keeps older pictures, the stream goes on with keyframes, and so does every later stream on that GPU with the codec and bit depth until the host restarts. The log line `Intel Quick Sync answers lost pictures` says which way a stream starts with.

A loss gets a keyframe as well when the encoder keeps no picture from before it. That can happen when a loss of about five to seven pictures follows an earlier one. H.264, AV1, drivers without the function and devices that ask for keyframes always get one. So does everyone with **Long-term reference frames** set to 0 (`amd_ltr_frames`, also for one device under **Encoder overrides**).

H.264 gets a larger bitrate buffer than the other codecs: five pictures' share of the bitrate, and never less than 80 KB, more above 1080p in step with the picture's size. With a smaller one Intel's H.264 encoder leaves most of the bitrate unused and fills it with padding, so the picture can stay blurred even at a high bitrate, and at a low one it can stand still. The price is a larger picture after a hard cut and after every lost picture, at most about the size of the buffer. The bitrate stays a tenth below what H.264 pictures of the stream's size may hold, which matters for small ones: 134 Mbps at 854x480 and 60 fps. H.264 also has a lowest bitrate that the driver won't go below, about 2.1 Mbps at 1080p60 and 8.6 at 4K60. Once a stream has met it, the host's own bitrate control stops there and packets are paced for it, also when a device asks for less. For HEVC and AV1 the [stream preset](configuration.md#stream-presets) sets the buffer: one picture with **Lowest latency**, five with **Reference quality**, else two.

The log line `Intel Quick Sync is far from its bitrate` comes at most once a stream, when ten seconds of pictures came to far more or far less than the bitrate the encoder was opened with. `written_kbps` is what the encoder wrote, `without_padding_kbps` the part of it that is picture. A still desktop doesn't count. A sharp picture with little in it, at a high bitrate, can cause the line too.

## A slow first picture

Quick Sync's colour conversion is a D3D11 shader that Intel's driver translates for the GPU. One shader for every kind of stream took a UHD 620 over ten seconds, again for every stream, and clients give up after ten seconds without a picture. An Intel GPU therefore gets a small shader for the stream at hand: SDR, PQ or HLG, the capture's format, tone mapping, and the capture's own size or a scaled one. The host has the driver translate those the stream can need while it still answers the launch, for which clients wait longer, and one device and its shaders serve all the codecs of the startup check. The host log has the line `colour conversion made ready before the client connects` with the time of each call, the driver version and whether the driver keeps translated shaders. `Quick Sync's first colour conversion was slow` means that a stream still had to wait for it; without that line, a driver that translates on a thread of its own may still have held up the first picture. `the colour conversion for this kind of stream was refused` means that the driver did not take a small shader: the one for every kind runs instead, with the long first start. When a capture opens again during a stream, as after HDR is switched, the driver translates one small shader at that moment. A launch is held for at most 25 seconds. After that the stream starts anyway, and the log says that the driver still prepares the conversion.

## Verify the Windows encoder

Use an idle test PC and a release build. The synthetic performance probe does not need a capture of the user's desktop. For hybrid hardware pass `--config` with the path to a profile that selects the Intel adapter.

```powershell
.\butterpollo-performance.exe --encoder qsv --codec h264 --width 1280 --height 720 --fps 60 --seconds 3 --synthetic 8 --paced --idr-interval 60
```

Check the output for `encoder` equal to `qsv`, the Intel adapter name, completed frames, bytes and recovery keyframes. Repeat with `--codec hevc` and `--codec av1` for advertised modes. Record any driver refusal. With an AMD or NVIDIA adapter explicitly selected, the same `--encoder qsv` request must fail.

Follow with a real client on an isolated host. Check the first picture, color, bitrate changes, recovery after packet loss, disconnect and reconnect. Record the Windows build, graphics driver, GPU and codec for each test in the [hardware matrix](hardware-matrix.md). Throughput from synthetic frames does not measure end-to-end delay.
