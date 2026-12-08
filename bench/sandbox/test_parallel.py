import sys
import tempfile
import threading
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.sandbox import parallel


class ClaimsTests(unittest.TestCase):
    def test_overlapping_edits_wait_and_report_the_winner(self):
        claims = parallel.Claims()
        self.assertIsNone(claims.acquire('world.car.material', 1))
        started = threading.Event()
        result = []

        def competing():
            started.set()
            result.append(claims.acquire('world.car.material.color', 2))

        thread = threading.Thread(target=competing)
        thread.start()
        self.assertTrue(started.wait(1))
        # A distinct property is not blocked by the in-flight claim.
        self.assertIsNone(claims.acquire('world.car.speed', 3))
        claims.release('world.car.speed', 3, True)
        claims.release('world.car.material', 1, True)
        thread.join(1)
        self.assertFalse(thread.is_alive())
        self.assertEqual(result, [1])
        self.assertIsNone(claims.acquire('fn:surface', 4))
        claims.release('fn:surface', 4, True)
        self.assertEqual(claims.acquire('fn:surface', 5), 4)
        self.assertFalse(parallel.overlapping('world.car', 'world.cargo'))

    def test_failed_edit_releases_its_place(self):
        claims = parallel.Claims()
        self.assertIsNone(claims.acquire('world.car.speed', 1))
        claims.release('world.car.speed', 1, False)
        self.assertIsNone(claims.acquire('world.car.speed', 2))
        claims.release('world.car.speed', 2, True)


class PatchTests(unittest.TestCase):
    source = 'fn surface() -> f32 {\n    return 0.16;\n}\nfn other() -> f32 {\n    return 1.0;\n}\n'

    def test_rederive_preserves_unrelated_changes_and_refuses_same_definition(self):
        original = parallel.declaration(self.source, 'surface')
        fresh = self.source.replace('return 1.0', 'return 2.0')
        patch = parallel.derive_patch(fresh, 'a' * 64, 'surface', original, '0.16', '0.55')
        self.assertIn('base #' + 'a' * 64, patch)
        self.assertIn('return 0.55;', patch)
        self.assertNotIn('fn other', patch)
        with self.assertRaises(parallel.Conflict):
            parallel.derive_patch(fresh.replace('0.16', '0.2'), 'b' * 64,
                                  'surface', original, '0.16', '0.55')

    def test_stale_verify_fetches_and_derives_again(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = parallel.Parallel(SimpleNamespace(tmp=directory, endpoint='socket'),
                                       {'retries': []})
            runner.original['surface'] = parallel.declaration(self.source, 'surface')
            sources = iter([{'text': self.source, 'ir_hash': 'a' * 64},
                            {'text': self.source.replace('1.0', '2.0'), 'ir_hash': 'b' * 64}])
            runner.required = lambda *args: next(sources)
            seen = []

            def cli(command, endpoint, path):
                seen.append((command, Path(path).read_text()))
                if len(seen) == 1:
                    return 1, {'ok': False, 'error': {'code': 'E_PATCH_STALE_BASE'}}
                return 0, {'ok': True}

            runner.cli = cli
            barrier = Mock()
            runner.patch(3, 'fn:surface', ('0.16', '0.55'), barrier)
            barrier.wait.assert_called_once_with(timeout=120)
            self.assertEqual([x[0] for x in seen], ['verify', 'verify', 'patch'])
            self.assertIn('#' + 'a' * 64, seen[0][1])
            self.assertIn('#' + 'b' * 64, seen[1][1])
            self.assertEqual(seen[1][1], seen[2][1])
            self.assertEqual(runner.report['retries'][0]['cause'], 'E_PATCH_STALE_BASE')

    def test_stale_state_unit_retries_but_assertion_reports_conflict(self):
        runner = parallel.Parallel(SimpleNamespace(tmp='.', endpoint='socket'), {'retries': []})
        responses = iter([(4, {'ok': False, 'error': {'code': 'E_UNIT_STALE_BASE'}}),
                          (4, {'ok': False, 'error': {'code': 'E_EXEC_TRAP',
                              'details': {'fault': {'trap': 'TRAP_ASSERT'}}}})])
        runner.cli = lambda *args: next(responses)
        with self.assertRaises(parallel.Conflict):
            runner.exec(1, 'assert false;', 'edit')
        self.assertEqual(runner.report['retries'][0]['cause'], 'E_UNIT_STALE_BASE')


class PixelsTests(unittest.TestCase):
    def test_row_requires_actual_label_and_time(self):
        image = bytearray(320 * 180 * 3)
        row, ident, milliseconds = 2, 9, 1234
        y = 5 + 10 * row

        def pixel(x, yy, rgb):
            offset = (yy * 320 + x) * 3
            image[offset:offset + 3] = rgb

        for dy in range(7):
            pixel(5, y + dy, b'\x00\xff\xff')
        probe = [89, 89, 89]
        for dy in range(7):
            for x in range(70, 73):
                pixel(x, y + dy, bytes(probe))
        chars = [(8 + i * 6, c) for i, c in enumerate('CAR SIZE'.ljust(10))]
        chars += [(128 - i * 6, c) for i, c in enumerate(str(milliseconds)[::-1])]
        chars += [(134, 'M'), (140, 'S')]
        for x, char in chars:
            for dy, bits in enumerate(parallel.FONT[char]):
                for dx in range(5):
                    if bits & (1 << (4 - dx)):
                        pixel(x + dx, y + dy, b'\xff\xff\xff')
        self.assertGreater(parallel.hud_pixels(image, row, ident, milliseconds, probe), 7)
        self.assertEqual(parallel.hud_pixels(image, row, ident, milliseconds + 1, probe), 0)
        self.assertEqual(parallel.hud_pixels(image, row, 1, milliseconds, probe), 0)
        self.assertEqual(parallel.hud_pixels(image, row - 1, ident, milliseconds, probe), 0)
        self.assertEqual(parallel.hud_pixels(image, row, ident, milliseconds, [0, 0, 0]), 0)
        with self.assertRaises(ValueError):
            parallel.hud_pixels(b'bad', row, ident, milliseconds, probe)

    def test_value_probes_show_the_edit(self):
        self.assertEqual(parallel.probe_rgb(1, {'x': 1.0, 'y': 0.0, 'z': 0.0}), [255, 0, 0])
        self.assertEqual(parallel.probe_rgb(9, 1.4), [89, 89, 89])
        self.assertNotEqual(parallel.probe_rgb(8, -0.3), parallel.probe_rgb(8, -0.6))

    def test_scene_changes_exclude_the_overlay(self):
        before = bytes(320 * 180 * 3)
        after = bytearray(before)
        after[(5 * 320 + 5) * 3] = 255
        after[(130 * 320 + 200) * 3] = 255
        self.assertEqual(parallel.scene_evidence(before, after, 1), (1, 1))


if __name__ == '__main__':
    unittest.main()
