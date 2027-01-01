"""No display or permissions needed for the signed host launcher checks."""
import signal
import unittest
from unittest.mock import Mock, patch

from stream import PATCHES, SlotHost, furthest, patch_colours
import lifecycle


class SlotTests(unittest.TestCase):
    @patch('lifecycle.time.sleep')
    def test_crash_during_playback_waits_for_sound_after_the_first_picture(self, sleep):
        host, receiver, log = Mock(), Mock(), Mock()
        receiver.poll.return_value = None
        log.read_bytes.side_effect = [b'AUDIO channels=2\nFRAME 1\n', b'Received first audio packet\n']
        sleep.side_effect = lambda _: host.kill.assert_not_called()
        lifecycle.crash_during_playback(host, receiver, log)
        sleep.assert_called_once()
        host.kill.assert_called_once()

    def test_an_ended_receiver_does_not_count_as_a_crash_during_playback(self):
        host, receiver, log = Mock(), Mock(), Mock()
        receiver.poll.return_value = 0
        log.read_bytes.return_value = b'Received first audio packet\n'
        with self.assertRaises(RuntimeError):
            lifecycle.crash_during_playback(host, receiver, log)
        host.kill.assert_not_called()

    @patch('stream.os.kill')
    @patch('stream.subprocess.run')
    @patch('stream.subprocess.Popen')
    def test_only_signal_the_app_with_our_profile(self, spawn, ps, kill):
        spawn.return_value.stdout.readline.return_value = 'pid 321\n'
        ps.return_value.returncode = 0
        ps.return_value.stdout = 'rubylight --config-dir /test/private --bind 127.0.0.1'
        host = SlotHost('slot', '/test/private', spawn)
        host.send_signal(signal.SIGTERM)
        kill.assert_called_once_with(321, signal.SIGTERM)
        ps.return_value.stdout = 'rubylight --config-dir /test/private-other --bind 127.0.0.1'
        host.kill()
        kill.assert_called_once()
        with self.assertRaises(RuntimeError):
            SlotHost('slot', '/test/private', spawn)


class ColourTests(unittest.TestCase):
    @staticmethod
    def picture(colours, depth, full, tag, weights=(.2126, .0722)):
        """A 640x120 picture of the patches side by side, as nightjar-cli writes one down."""
        kr, kb = weights
        size, step = (2, 2 ** (depth - 8)) if depth > 8 else (1, 1)
        planes = [[], [], []]
        for r, g, b in ([v / 255 for v in colour] for colour in colours):
            y = kr * r + (1 - kr - kb) * g + kb * b
            cb, cr = (b - y) / (2 * (1 - kb)), (r - y) / (2 * (1 - kr))
            peak = 2 ** depth - 1
            planes[0].append(y * peak if full else (16 + 219 * y) * step)
            for plane, value in zip(planes[1:], (cb, cr)):
                plane.append(128 * step + value * (peak if full else 224 * step))
        data = b''.join(b''.join(round(v).to_bytes(size, 'little') * wide for v in plane) * high
                        for plane, wide, high in zip(planes, (80, 40, 40), (120, 60, 60)))
        form = 'yuv420p' if depth == 8 else f'yuv420p{depth}le'
        return f'BPFRAME 640 120 {form} {depth} {2 if full else 1} {tag} 3\n'.encode() + data

    def test_the_patches_are_read_as_the_picture_is_tagged(self):
        for depth in 8, 10:
            for full in False, True:
                for tag, weights in (1, (.2126, .0722)), (6, (.299, .114)), (9, (.2627, .0593)):
                    found = patch_colours(self.picture(PATCHES, depth, full, tag, weights), (0, 0, 1, 1))
                    self.assertLess(furthest(found, PATCHES), 2)

    def test_white_at_100_nits_in_pq_is_white(self):
        pq = [tuple(v * 255 for v in (.508, .508, .508))]
        found = patch_colours(self.picture(pq * 8, 10, True, 9, (.2627, .0593)), (0, 0, 1, 1), pq=True)
        self.assertLess(furthest(found, [(255, 255, 255)] * 8), 2)

    def test_a_wrong_tag_shows(self):
        found = patch_colours(self.picture(PATCHES, 10, False, 9), (0, 0, 1, 1))
        self.assertGreater(furthest(found, PATCHES), 6)
