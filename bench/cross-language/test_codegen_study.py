"""Check that codegen-study comparisons balance order across variants."""

from collections import Counter
from pathlib import Path
import runpy
import unittest


rotation = runpy.run_path(str(Path(__file__).parent / "codegen-study" / "rotation.py"))["balanced_order"]


class CodegenStudyRotationTests(unittest.TestCase):
    def test_each_variant_appears_twice_in_every_position(self):
        for count in (4, 6, 10):
            variants = list(range(count))
            orders = [rotation(variants, i) for i in range(2 * count)]
            for order in orders:
                self.assertEqual(set(order), set(variants))
            for position in range(count):
                self.assertEqual(Counter(order[position] for order in orders), Counter({v: 2 for v in variants}))
            self.assertEqual(orders[0], variants)
            self.assertEqual(orders[count], variants[::-1])

    def test_empty_rotation_is_rejected(self):
        with self.assertRaises(ValueError):
            rotation([], 0)


if __name__ == "__main__":
    unittest.main()
