"""Release-sized checks for an isolated Mac host. Called by stream.py under its lock."""
import json
import os
import re
import subprocess
import time
from start import Client, owner, stop


def until(read, description, timeout=12, interval=.15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if read():
            return
        time.sleep(interval)
    raise RuntimeError(f'timed out waiting for {description}')


def verify_clip(web, session, profile, codec, mode):
    response = session.post(web + '/api/dvr/clip', json={'duration_secs': 5}, timeout=10)
    if not response.ok:
        raise RuntimeError(f'clip save: {response.status_code} {response.text[:200]}')
    path = profile / 'clips' / (response.json()['clip']['id'] + '.mp4')
    tracks = subprocess.check_output(['ffprobe', '-v', 'error', '-show_streams', '-of', 'json', path])
    streams = json.loads(tracks)['streams']
    codecs = {s['codec_name'] for s in streams}
    assert any((s.get('width'), s.get('height')) == mode[:2] for s in streams), mode
    assert {codec, 'opus'} <= codecs, codecs
    # Preserve the video track's own time base. Rounding variable packet durations
    # to the average frame rate can manufacture duplicate timestamps on output.
    result = subprocess.run(['ffmpeg', '-xerror', '-v', 'error', '-i', path, '-enc_time_base:v', 'demux',
                             '-fps_mode', 'passthrough', '-f', 'null', '-'], check=True, timeout=10,
                            stderr=subprocess.PIPE)
    assert not result.stderr, result.stderr.decode(errors='replace')
    print(f'PASS replay decoded {codec} + opus', flush=True)


def verify_curtain(web, session, video):
    """Check frames delivered after the panel helper has reported full coverage."""
    def covered():
        state = session.get(web + '/api/privacy-curtain', timeout=2).json()
        return state['active'] and state['coverage_complete'] and state['monitors_covered'] > 0

    until(covered, 'physical screens covered', timeout=1.5, interval=.05)
    time.sleep(.2)
    start = video.stat().st_size
    time.sleep(.3)
    sample = video.read_bytes()
    assert len(sample) > start and covered(), 'no new pictures under the curtain'
    pixels = subprocess.check_output(
        ['ffmpeg', '-v', 'error', '-f', 'h264', '-i', '-', '-vf', 'scale=64:36', '-pix_fmt', 'gray',
         '-f', 'rawvideo', '-'], input=sample, timeout=5)
    assert len(pixels) >= 64 * 36 and max(pixels[-64 * 36:]) > 48, 'client picture is black'
    print('PASS local screens covered, receiving a non-black picture')


def crash_during_playback(host, receiver, log):
    # The first picture can arrive while ScreenCaptureKit still opens sound. Killing the host
    # then can leave replayd starting a capture for an already dead client (macOS 27.3.1).
    def sound_arrived():
        if receiver.poll() is not None:
            raise RuntimeError(f'receiver stopped before the crash test: {log}')
        return b'Received first audio packet' in log.read_bytes()

    until(sound_arrived, 'first audio packet before the crash')
    host.kill()
    host.wait(10)


def exercise(args, work, launch_host, motion):
    """Restart even on a failed kill test, so the recovery journal gets its reader."""
    profile = work / 'config'
    before = subprocess.check_output([motion, '--state'])
    device = Client(work / 'paired', args.port)
    host = launch_host()
    try:
        web, session, enter = owner(args.port)
        device.pair(enter)
        apps = device.apps()
        app = apps['Desktop']

        def run(name, url, mode, codec, *, kill=False, clip=False, began=None):
            nonlocal host
            w, h, fps = mode
            first = work / (name + '.frame')
            first.unlink(missing_ok=True)
            env = dict(os.environ, BUTTERPOLLO_TEST_HOST='127.0.0.1', BUTTERPOLLO_TEST_PORT=str(args.port),
                       BUTTERPOLLO_TEST_FIRST_FRAME=str(first), BUTTERPOLLO_TEST_MIN_FPS=str(round(fps * args.min_fps_share)))
            # The receiver measures steady delivery after two seconds of warmup.
            duration = 8 if clip else 3 if args.relaunch or args.curtain else 5
            if args.curtain:
                video = work / 'curtain.h264'
                env['BUTTERPOLLO_TEST_BITSTREAM'] = str(video)
            command = [args.client, url, codec, str(w), str(h), str(fps), str(duration), str(args.bitrate), '4']
            log = work / (name + '.log')
            with log.open('w') as out, subprocess.Popen(command, env=env, stdout=out, stderr=subprocess.STDOUT) as receiver:
                try:
                    until(lambda: first.exists() and first.stat().st_size > 0, name + ' first picture', interval=.005)
                    if args.curtain:
                        verify_curtain(web, session, video)
                    if began is not None:
                        # First compressed frame arrival, verified below by the receiver's decoder.
                        print(f'{name} first_picture_ms={(time.monotonic() - began) * 1000:.1f}', flush=True)
                    if kill:
                        crash_during_playback(host, receiver, log)
                        host = launch_host()
                        assert device.info().findtext('PairStatus') == '1'
                        print('PASS restarted after SIGKILL during playback', flush=True)
                        return
                    if clip:
                        time.sleep(4)
                        verify_clip(web, session, profile, codec, mode)
                    assert receiver.wait(18) == 0, log
                finally:
                    if receiver.poll() is None:
                        receiver.kill()
                    first.unlink(missing_ok=True)
                    if args.curtain:
                        video.unlink(missing_ok=True)
            text = log.read_text()
            result = re.search(r'decoded_frames=(\d+) audio_packets=(\d+) failures=(\d+)', text)
            assert result and int(result[1]) > fps and int(result[2]) > 0 and result[3] == '0', log
            print(next(line for line in text.splitlines() if line.startswith('ARRIVAL_INTERVAL ')))
            print(f'PASS {name} {w}x{h} {codec} {result[0]}', flush=True)

        def restored():
            return not (profile / 'audio-recovery.json').exists() and subprocess.check_output([motion, '--state']) == before

        small, large = (1280, 720, 60), (1920, 1080, 60)
        if args.curtain:
            run('curtain', device.launch(app, *small), small, 'h264')
            device.cancel()
            until(lambda: not session.get(web + '/api/privacy-curtain', timeout=2).json()['active'], 'curtain removal')
            until(restored, 'sound and display restoration')
            return
        if args.relaunch:
            mode = small
            run('warmup', device.launch(app, *mode), mode, 'h264')
            for n in range(5):
                for label in ('same', 'resize'):
                    if label == 'resize':
                        mode = large if mode == small else small
                    began = time.monotonic()
                    device.cancel()
                    url = device.launch(app, *mode)
                    run(f'{label}-{n}', url, mode, 'h264', began=began)
            # The receiver disconnected normally. Replace the app without a quit.
            began = time.monotonic()
            run('replace', device.launch(apps['Second'], *small), small, 'h264', began=began)
            assert device.info().findtext('currentgame') == apps['Second']
            device.cancel()
            stop(host)
            until(restored, 'shutdown immediately after cancel')
            print('PASS immediate relaunch, app replacement and stop during release')
            return
        run('start', device.launch(app, *small), small, 'h264', clip=True)
        assert device.info().findtext('currentgame') == app
        resumed = device._get('/resume', rikey=bytes(range(16)).hex(), rikeyid='123',
                              surroundAudioInfo='196610', corever='1').findtext('sessionUrl0')
        run('reconnect', resumed, small, 'h264')
        device.cancel()
        run('resize', device.launch(app, *large), large, 'hevc', clip=True)
        device.cancel()
        stop(host)
        until(restored, 'display and sound restoration after quit')
        host = launch_host()
        assert device.info().findtext('PairStatus') == '1'
        run('crash', device.launch(app, *small), small, 'h264', kill=True)
        until(restored, 'display and sound restoration after crash')
        run('recovered', device.launch(app, *large), large, 'hevc')
        device.cancel()
        until(lambda: device.info().findtext('currentgame') == '0', 'quit')
    finally:
        if host.poll() is None:
            stop(host)
    until(restored, 'display and sound restoration at exit')
    print('PASS display geometry, audio output and mute state restored')
