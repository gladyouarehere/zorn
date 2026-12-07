"""Exercise the CD collision detector ports, their red-black trees and the agentlang trigonometry."""
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import cd_bench

CONTAINER = os.environ.get("AWFY_CHECKOUT") and os.environ.get("AGENTLANG")
STEP = "// One invocation is AWFY's inner benchmark loop"

# Replaces cd.step: drive both trees, including removal, which the benchmark never reaches, against
# reference tables, and count the sine and cosine results equal to java.lang.StrictMath.
CHECK = """
fn next_random(seed: u32) -> u32 { return (seed * 1309 + 13849) & 65535; }

// The black height of a subtree after checking its parent links and that red nodes have black children.
fn call_black_height(in t: CallTree, link: Option<Handle<CallNode>>, parent: Option<Handle<CallNode>>) -> u32 {
    match link {
        None => { return 1; }
        Some(node) => {
            assert call_same(t.nodes[node].parent, parent);
            let red = t.nodes[node].color == Color::Red;
            if red { assert call_is_black(in t, t.nodes[node].left) && call_is_black(in t, t.nodes[node].right); }
            let height = call_black_height(in t, t.nodes[node].left, link);
            assert height == call_black_height(in t, t.nodes[node].right, link);
            if red { return height; }
            return height + 1;
        }
    }
}

// The in-order walk must visit exactly the table's keys, in increasing order, with their values.
fn call_check(in t: CallTree, in present: Seq<bool>, in stored: Seq<f64>) -> void {
    assert call_is_black(in t, t.root);
    let height = call_black_height(in t, t.root, None);
    assert height > 0;
    let mut count = 0usize;
    match t.root {
        None => {}
        Some(root) => {
            assert is_none(t.nodes[root].parent);
            let mut previous: i32 = -1;
            let mut current = Some(call_minimum(in t, root));
            while is_some(current) {
                let node = unwrap(current);
                let key = t.nodes[node].key.value;
                assert key > previous;
                assert present[cast<usize>(key)] && t.nodes[node].value.x == stored[cast<usize>(key)];
                previous = key;
                count += 1;
                current = call_successor(in t, node);
            }
        }
    }
    let mut expected = 0usize;
    for i in 0usize..seq_len(in present) {
        if present[i] { expected += 1; }
    }
    assert count == expected;
}

fn call_tree_check(operations: u32, keys: u32) -> u64 {
    let mut tree = call_tree_new();
    let mut present: Seq<bool> = seq_new();
    let mut stored: Seq<f64> = seq_new();
    for _slot in 0u32..keys {
        seq_push(inout present, false);
        seq_push(inout stored, 0.0);
    }
    let mut seed: u32 = 74755;
    let mut removed: u64 = 0;
    for i in 0u32..operations {
        seed = next_random(seed);
        let index = cast<usize>(seed % keys);
        let key = CallSign { value: cast<i32>(seed % keys) };
        seed = next_random(seed);
        if seed % 3 == 0 {
            match call_remove(inout tree, key) {
                Some(old) => {
                    assert present[index] && old.x == stored[index];
                    removed += 1;
                }
                None => { assert !present[index]; }
            }
            present[index] = false;
            assert is_none(call_get(in tree, key));
        } else {
            let value = Vector3D { x: cast<f64>(i), y: 0.0, z: 0.0 };
            match call_put(inout tree, key, value) {
                Some(old) => { assert present[index] && old.x == stored[index]; }
                None => { assert !present[index]; }
            }
            present[index] = true;
            stored[index] = value.x;
            assert unwrap(call_get(in tree, key)).x == value.x;
        }
        call_check(in tree, in present, in stored);
    }
    for k in 0u32..keys {
        let index = cast<usize>(k);
        assert is_some(call_remove(inout tree, CallSign { value: cast<i32>(k) })) == present[index];
        if present[index] { removed += 1; }
        present[index] = false;
        call_check(in tree, in present, in stored);
    }
    assert is_none(tree.root);
    return removed;
}

fn voxel_black_height(in t: VoxelTree, link: Option<Handle<VoxelNode>>, parent: Option<Handle<VoxelNode>>) -> u32 {
    match link {
        None => { return 1; }
        Some(node) => {
            assert voxel_same(t.nodes[node].parent, parent);
            let red = t.nodes[node].color == Color::Red;
            if red { assert voxel_is_black(in t, t.nodes[node].left) && voxel_is_black(in t, t.nodes[node].right); }
            let height = voxel_black_height(in t, t.nodes[node].left, link);
            assert height == voxel_black_height(in t, t.nodes[node].right, link);
            if red { return height; }
            return height + 1;
        }
    }
}

// Key i is the voxel (2 * (i % 7), 2 * (i / 7) - 10), so the order compares x before y.
fn voxel_key(i: u32) -> Vector2D {
    return Vector2D { x: 2.0 * cast<f64>(i % 7), y: 2.0 * cast<f64>(i / 7) - 10.0 };
}

fn voxel_index(key: Vector2D) -> usize {
    return cast<usize>(key.x / 2.0) + 7 * cast<usize>((key.y + 10.0) / 2.0);
}

fn voxel_check(in t: VoxelTree, in present: Seq<bool>, in stored: Seq<usize>) -> void {
    assert voxel_is_black(in t, t.root);
    let height = voxel_black_height(in t, t.root, None);
    assert height > 0;
    let mut count = 0usize;
    match t.root {
        None => {}
        Some(root) => {
            assert is_none(t.nodes[root].parent);
            let mut previous: Option<Vector2D> = None;
            let mut current = Some(voxel_minimum(in t, root));
            while is_some(current) {
                let node = unwrap(current);
                let key = t.nodes[node].key;
                match previous {
                    Some(before) => { assert v2_compare(before, key) < 0; }
                    None => {}
                }
                let index = voxel_index(key);
                assert present[index] && t.nodes[node].value == stored[index];
                previous = Some(key);
                count += 1;
                current = voxel_successor(in t, node);
            }
        }
    }
    let mut expected = 0usize;
    for i in 0usize..seq_len(in present) {
        if present[i] { expected += 1; }
    }
    assert count == expected;
}

fn voxel_tree_check(operations: u32, keys: u32) -> u64 {
    let mut tree = voxel_tree_new();
    let mut present: Seq<bool> = seq_new();
    let mut stored: Seq<usize> = seq_new();
    for _slot in 0u32..keys {
        seq_push(inout present, false);
        seq_push(inout stored, 0);
    }
    let mut seed: u32 = 74755;
    let mut removed: u64 = 0;
    for i in 0u32..operations {
        seed = next_random(seed);
        let index = cast<usize>(seed % keys);
        let key = voxel_key(seed % keys);
        seed = next_random(seed);
        if seed % 3 == 0 {
            match voxel_remove(inout tree, key) {
                Some(old) => {
                    assert present[index] && old == stored[index];
                    removed += 1;
                }
                None => { assert !present[index]; }
            }
            present[index] = false;
            assert is_none(voxel_get(in tree, key));
        } else {
            let value = cast<usize>(i);
            match voxel_put(inout tree, key, value) {
                Some(old) => { assert present[index] && old == stored[index]; }
                None => { assert !present[index]; }
            }
            present[index] = true;
            stored[index] = value;
            assert unwrap(voxel_get(in tree, key)) == value;
        }
        voxel_check(in tree, in present, in stored);
    }
    for k in 0u32..keys {
        let index = cast<usize>(k);
        assert is_some(voxel_remove(inout tree, voxel_key(k))) == present[index];
        if present[index] { removed += 1; }
        present[index] = false;
        voxel_check(in tree, in present, in stored);
    }
    assert is_none(tree.root);
    return removed;
}

fn trig_matches() -> u64 {
    let mut matches: u64 = 0;
@TRIG@
    return matches;
}

fn cd.step(inout state: State, _dt: f64) -> void {
    let calls = call_tree_check(@OPERATIONS@, @CALL_KEYS@);
    let voxels = voxel_tree_check(@OPERATIONS@, @VOXEL_KEYS@);
    state.checksum = (calls << 40) | (voxels << 20) | trig_matches();
}
"""
OPERATIONS, CALL_KEYS, VOXEL_KEYS = 10000, 61, 211

STRICT_TRIG = """
public final class StrictTrig {
    public static void main(String[] args) {
        for (String arg : args) {
            double x = Double.parseDouble(arg);
            System.out.println(Double.doubleToRawLongBits(StrictMath.sin(x)) + " " +
                               Double.doubleToRawLongBits(StrictMath.cos(x)));
        }
    }
}
"""


def lcg(seed):
    return (seed * 1309 + 13849) & 65535


def removals(operations, keys):
    """The removals that find their key, including draining the tree at the end."""
    seed, present, removed = 74755, set(), 0
    for _ in range(operations):
        seed = lcg(seed)
        key = seed % keys
        seed = lcg(seed)
        if seed % 3 == 0:
            removed += key in present
            present.discard(key)
        else:
            present.add(key)
    return removed + len(present)


def trig_inputs():
    """The benchmark's frame times, both sides of every branch threshold, near multiples of pi/2 and a spread."""
    values = [i / 10.0 for i in range(200)]
    edges = (7.450580596923828e-09, 0.2999999523162842, 0.3, 0.5, 0.78125, 0.7812504768371582,
             0.7853981633974483, 0.7853984832763672, 1.570796012878418, 1.5707963267948966,
             1.5707969665527344, 2.356194490192345, 2.3561935424804688, math.pi)
    for edge in edges:
        values += [edge, math.nextafter(edge, 0.0), math.nextafter(edge, math.inf)]
    values += [k * (math.pi / 2) for k in (2, 3, 4, 7, 10, 31, 32, 33, 100, 1000, 12345, 654321, 1000000)]
    # Close enough to 41609, 58285, 83218 and 104953 times pi/2 to need the third reduction round.
    values += [65359.26436160885, 91553.86390724055, 130718.5287232177, 164859.7868861048]
    seed = 74755
    for _ in range(64):
        seed = lcg(seed)
        values.append((seed - 32768) * 50.0 + seed / 65536.0)
    return values + [-value for value in values]


def literal(value):
    mantissa, _, exponent = repr(value).partition("e")
    if "." not in mantissa:
        mantissa += ".0"
    return mantissa + (f"e{int(exponent)}" if exponent else "")


class CDTests(unittest.TestCase):
    @unittest.skipUnless(CONTAINER, "requires the shared benchmark container")
    def test_all_implementations_at_four_aircraft_counts(self):
        expected_collisions = {"100": 4305, "250": 10830, "500": 14484, "1000": 14484}
        command = [sys.executable, "-IB", str(HERE / "cd_bench.py"), os.environ["AWFY_CHECKOUT"],
                   "--rounds", "1", "--samples", "1", "--warmup", "0"]
        for size in expected_collisions:
            command.extend(("--aircraft", size))
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(report["expected_collisions"], expected_collisions)
        self.assertEqual(set(report["sizes"]), set(expected_collisions))
        for size, expected in report["expected_collisions"].items():
            implementations = report["sizes"][size]["implementations"]
            self.assertEqual(set(implementations), {
                "agentlang (arena)", "C++ (upstream)", "Rust", "Go", "Java (upstream)",
                "Node.js (upstream)", "Python (upstream)",
            })
            for language, result in implementations.items():
                with self.subTest(aircraft=size, implementation=language):
                    run, = result["runs"]
                    self.assertEqual((run["result"], run["result_final"]), (expected, expected))
                    self.assertEqual(len(run["ns_per_step"]), 1)
                    self.assertGreater(run["ns_per_step"][0], 0)
                    self.assertGreater(run["peak_rss_kib"], 0)

    @unittest.skipUnless(CONTAINER, "requires the shared benchmark container")
    def test_agentlang_trees_and_trigonometry(self):
        source = (HERE / "cd.al").read_text()
        self.assertEqual(source.count(STEP), 1)
        inputs = trig_inputs()
        with tempfile.TemporaryDirectory(prefix="al-cd-check-") as temporary:
            out = Path(temporary)
            (out / "StrictTrig.java").write_text(STRICT_TRIG)
            lines = subprocess.check_output(["java", out / "StrictTrig.java", *map(repr, inputs)], text=True).split()
            strict = [struct.unpack("<d", struct.pack("<q", int(bits)))[0] for bits in lines]
            self.assertEqual(len(strict), 2 * len(inputs))
            checks = []
            for x, sine, cosine in zip(inputs, strict[0::2], strict[1::2]):
                checks.append(f"    if sine({literal(x)}) == {literal(sine)} {{ matches += 1; }}")
                checks.append(f"    if cosine({literal(x)}) == {literal(cosine)} {{ matches += 1; }}")
            check = (CHECK.replace("@TRIG@", "\n".join(checks)).replace("@OPERATIONS@", f"{OPERATIONS}u32")
                     .replace("@CALL_KEYS@", f"{CALL_KEYS}u32").replace("@VOXEL_KEYS@", f"{VOXEL_KEYS}u32"))
            program = out / "cd_check.al"
            program.write_text(source[:source.index(STEP)] + check)
            host, manifest = cd_bench.build_cell(out, Path(os.environ["AGENTLANG"]), program)
            output = subprocess.run([host, "step", manifest["path"], "--steps", "1", "--samples", "1",
                                     "--warmup", "0", "--validate", "1"], capture_output=True, text=True)
            self.assertEqual(output.returncode, 0, output.stdout + output.stderr)
            result = json.loads(output.stdout)["result"]
        self.assertEqual(result >> 40, removals(OPERATIONS, CALL_KEYS))
        self.assertEqual((result >> 20) & 0xFFFFF, removals(OPERATIONS, VOXEL_KEYS))
        self.assertEqual(result & 0xFFFFF, 2 * len(inputs))


if __name__ == "__main__":
    unittest.main()
