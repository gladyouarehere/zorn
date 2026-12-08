"""Independent oracle and collision tests for the map-lookup focus case."""
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

CASES = Path(__file__).resolve().parent
sys.path.insert(0, str(CASES.parents[1]))
spec = importlib.util.spec_from_file_location("map_lookup", CASES / "map-lookup.py")
lookup = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lookup)


class MapLookupOracle(unittest.TestCase):
    def setUp(self):
        self.prep = {"expected": lookup.expected(lookup.N)["lookup_mixed_zipf"],
                     "commands": {"zorn": ["zorn"], "c": ["c"]}}
        result, fingerprint = self.prep["expected"]
        self.good = {"result": result, "result_final": fingerprint}

    def test_independent_result_and_final_fingerprint(self):
        lookup.check(self.prep, "zorn", self.good)
        for key in ("result", "result_final"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                lookup.check(self.prep, "c", {**self.good, key: self.good[key] ^ 1})

    def test_each_iteration_is_checked(self):
        result, fingerprint = self.prep["expected"]
        valid = {"result": result, "fingerprint": fingerprint, "initial_fingerprint": fingerprint, "ns": 42}

        class Context:
            def __init__(self, rows):
                self.rows = iter(rows)

            def run_json(self, *_):
                return next(self.rows)

        with patch.object(lookup, "RUNS", 2):
            row = lookup.sample(Context([valid, valid]), self.prep, "c")
            self.assertEqual((row["result"], row["result_final"]), (result, fingerprint))
            for broken in ({**valid, "result": result ^ 1}, {**valid, "fingerprint": fingerprint ^ 1},
                           {**valid, "initial_fingerprint": fingerprint ^ 1}, {**valid, "ns": 0}):
                with self.subTest(broken=broken), self.assertRaises(ValueError):
                    lookup.sample(Context([valid, broken]), self.prep, "c")
            packed = (fingerprint << 32) | result
            zorn = {"result_final": packed, "ns_per_step": [42]}
            self.assertEqual(lookup.sample(Context([zorn, zorn]), self.prep, "zorn")["result"], result)
            with self.assertRaises(ValueError):
                lookup.sample(Context([zorn, {**zorn, "result_final": packed ^ 1}]), self.prep, "zorn")

    def test_control_collisions_hits_misses_and_read_only(self):
        source = r'''
#define main map_bench_main
#include "map_c.c"
#undef main
#include <assert.h>
int main(void) {
    static unsigned char seen[CAPACITY][2][KEY_BYTES];
    static unsigned counts[CAPACITY];
    unsigned char third[KEY_BYTES];
    size_t bucket = 0;
    for (uint32_t i = 0; i <= 2 * CAPACITY; ++i) {
        unsigned char key[KEY_BYTES];
        key_for(key, i);
        bucket = hash_key(key) % CAPACITY;
        if (counts[bucket] == 2) { memcpy(third, key, KEY_BYTES); break; }
        memcpy(seen[bucket][counts[bucket]++], key, KEY_BYTES);
    }
    assert(counts[bucket] == 2);
    assert(memcmp(seen[bucket][0], seen[bucket][1], KEY_BYTES) != 0);
    map_t map = {0};
    assert(insert(&map, seen[bucket][0], 11));
    assert(insert(&map, seen[bucket][1], 22));
    map_t before = map;
    size_t a = index_of(&map, seen[bucket][0]), b = index_of(&map, seen[bucket][1]);
    assert(a != SIZE_MAX && b != SIZE_MAX && a != b);
    assert(map.entries[a].value == 11 && map.entries[b].value == 22);
    assert(index_of(&map, third) == SIZE_MAX);
    assert(memcmp(&map, &before, sizeof map) == 0);
    return 0;
}
'''
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            (path / "collision.c").write_text(source)
            subprocess.run(["cc", "-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                            "-I", str(lookup.HASHMAP), str(path / "collision.c"), "-o", str(path / "collision")],
                           check=True)
            subprocess.run([str(path / "collision")], check=True)


if __name__ == "__main__":
    unittest.main()
