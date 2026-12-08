import json
import socket
import sys
import tempfile
import threading
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.sandbox import showcase


class TimingTests(unittest.TestCase):
    def test_bracket_and_nearest_rank(self):
        self.assertEqual(showcase.gaps([0, 10, 30, 60, 100], 12, 65),
                         {'p50_ns': 30, 'p95_ns': 40, 'max_ns': 40, 'intervals': 3})

    def test_missing_and_invalid_evidence(self):
        for stamps, start, end in [([1], 1, 1), ([2, 3], 1, 3), ([1, 2], 1, 3),
                                   ([1, 1, 3], 1, 3), ([1, 2], 2, 1)]:
            with self.subTest(stamps=stamps, start=start, end=end):
                with self.assertRaises(ValueError):
                    showcase.gaps(stamps, start, end)

    def test_proxy_forwards_and_times_real_socket_messages(self):
        with tempfile.TemporaryDirectory() as directory:
            endpoint = Path(directory) / 'host.sock'
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(str(endpoint))
                server.listen(1)
                received = []
                def host():
                    with server.accept()[0] as peer, peer.makefile('rb') as lines:
                        for line in lines:
                            received.append(json.loads(line)['method'])
                            peer.sendall(b'{"ok":true}\n')
                worker = threading.Thread(target=host)
                worker.start()
                with showcase.TimingProxy(Path(directory) / 'proxy.sock', str(endpoint)) as proxy:
                    with socket.socket(socket.AF_UNIX) as client:
                        client.connect(str(proxy.path))
                        with client.makefile('rb') as replies:
                            for method in ('inspect', 'source', 'patch'):
                                client.sendall(json.dumps({'method': method}).encode() + b'\n')
                                self.assertEqual(replies.readline(), b'{"ok":true}\n')
                worker.join(5)
                self.assertFalse(worker.is_alive())
                self.assertEqual(received, ['inspect', 'source', 'patch'])
                timing = proxy.timing()
                self.assertGreaterEqual(timing['verify_and_build_ns'], 0)
                self.assertGreaterEqual(timing['submit_to_reply_ns'], 0)


class PixelTests(unittest.TestCase):
    def test_native_rgb_features_and_difference(self):
        data = bytes(50 * 320 * 3) + bytes([80, 0, 0, 90, 0, 90, 0, 100, 100,
                      10, 45, 100, 70, 80, 100, 100, 100, 60]) + bytes((showcase.PIXELS-50*320-6)*3)
        f = showcase.features(data)
        self.assertEqual([f[k] for k in ('red', 'magenta', 'cyan', 'rain', 'splash', 'moon')], [1]*6)
        self.assertEqual(showcase.changed(data, bytes(len(data))), 6)

    def test_static_green_changes_ignore_moving_red(self):
        baseline = bytes([20, 80, 20, 100, 0, 0]) + bytes((showcase.PIXELS-2)*3)
        after = bytes([30, 110, 30, 0, 0, 0]) + bytes((showcase.PIXELS-2)*3)
        self.assertEqual(showcase.terrain_change(baseline, baseline, after), (1, 50))
        self.assertEqual(showcase.terrain_change(after, baseline, after), (0, 0))
        self.assertEqual(showcase.unchanged_green(baseline, baseline), 1)
        self.assertEqual(showcase.unchanged_green(baseline, after), 0)

    def test_invalid_images_rejected(self):
        with self.assertRaises(ValueError):
            showcase.features(b'bad')
        with self.assertRaises(ValueError):
            showcase.changed(b'bad', b'bad')


    def test_moon_projection_tracks_a_full_orbit(self):
        x, y = showcase.moon_projection(0, 0, -.15)
        self.assertAlmostEqual(x, 160)
        self.assertGreater(y, 0)
        self.assertIsNone(showcase.moon_projection(3.141592653589793, 0, -.15))

class TemplateTests(unittest.TestCase):
    def test_exact_hashes_and_missing_types(self):
        inspect = {'ir_hash': 'abcdef00', 'manifest': {'types': {'12345678': {'name': 'Sandbox'}}}}
        self.assertEqual(showcase.substitute('base #{{ir_hash}} #{{type_hash:Sandbox}}', inspect),
                         'base #abcdef00 #12345678')
        with self.assertRaises(KeyError):
            showcase.substitute('#{{type_hash:Unknown}}', inspect)
        with self.assertRaises(ValueError):
            showcase.substitute('{{unknown}}', inspect)


if __name__ == '__main__':
    unittest.main()
