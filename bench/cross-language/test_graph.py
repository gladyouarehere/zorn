"""Graph oracles and cross-language ports, including exact traversal orders."""
from collections import deque
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
graph_dir = str(HERE / "graph")
sys.path.insert(0, graph_dir)
import graph_bench
sys.path.remove(graph_dir)

oracle = graph_bench.oracle


class GraphOracleTests(unittest.TestCase):
    def test_graph_oracle_does_not_reuse_another_suite_module(self):
        other = object()
        with mock.patch.dict(sys.modules, {"oracle": other}):
            loaded = graph_bench.load_oracle()
            self.assertEqual(loaded.solve(16, "dijkstra")["checksum"], 1420)
            self.assertIs(sys.modules["oracle"], other)

    def test_shortest_paths_against_bellman_ford_and_grid_bfs(self):
        n = 16
        graph = oracle.neighbors(n, "dijkstra")
        dist = [1073741823] * n
        dist[0] = 0
        for _ in range(n - 1):
            previous = dist[:]
            for v, edges in enumerate(graph):
                for to, weight in edges:
                    dist[to] = min(dist[to], previous[v] + weight)
        result = oracle.solve(n, "dijkstra")
        self.assertEqual(result["checksum"], sum((i + 1) * d for i, d in enumerate(dist)))
        self.assertEqual(result["checksum"], 1420)
        self.assertEqual(result["order"], [0, 8, 6, 7, 1, 4, 9, 12, 2, 5, 10, 14, 13, 15, 3, 11])
        grid = oracle.neighbors(n, "astar")
        distance = [-1] * n
        distance[0] = 0
        queue = deque([0])
        while queue:
            v = queue.popleft()
            for to, _ in grid[v]:
                if distance[to] < 0:
                    distance[to] = distance[v] + 1
                    queue.append(to)
        astar = oracle.solve(n, "astar")
        self.assertEqual(astar["checksum"], distance[-1])
        self.assertEqual(distance[-1], 6)
        path = astar["path"]
        self.assertEqual((path[0], path[-1], len(path) - 1), (0, n - 1, distance[-1]))
        for start, end in zip(path, path[1:]):
            self.assertIn((end, 1), grid[start])

    def test_orders_and_topological_edges(self):
        expected = {
            "bfs": [0, 1, 4, 6, 8, 2, 10, 12, 14, 5, 7, 9, 3, 11, 13, 15],
            "dfs": [0, 8, 9, 14, 15, 2, 3, 12, 13, 10, 11, 6, 7, 4, 5, 1],
            "topological": [0, 3, 5, 1, 6, 2, 4, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            "astar": [0, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 13, 14, 15],
        }
        for mode, order in expected.items():
            self.assertEqual(oracle.solve(16, mode)["order"], order)
        order = oracle.solve(100, "topological")["order"]
        self.assertEqual(len(set(order)), 100)
        position = {vertex: i for i, vertex in enumerate(order)}
        for v, edges in enumerate(oracle.neighbors(100, "topological")):
            for to, _ in edges:
                self.assertLess(position[v], position[to])

    def test_mismatched_order_is_rejected_even_with_matching_checksum(self):
        process = subprocess.CompletedProcess([], 0,
            stdout=json.dumps({"checksum": 3, "elapsed_ns": 1, "order": [0, 2, 1], "path": [0, 2]}),
            stderr="__AL_PEAK_RSS_KIB__=1\n")
        with mock.patch.object(graph_bench.subprocess, "run", return_value=process):
            with self.assertRaisesRegex(ValueError, "visitation order mismatch"):
                graph_bench.sample(["fake"], "launcher", False, {"checksum": 3, "order": [0, 1, 2], "path": [0, 2]})
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                graph_bench.sample(["fake"], "launcher", False, {"checksum": 4, "order": [0, 2, 1], "path": [0, 2]})
            with self.assertRaisesRegex(ValueError, "reconstructed path mismatch"):
                graph_bench.sample(["fake"], "launcher", False, {"checksum": 3, "order": [0, 2, 1], "path": [0, 1, 2]})

    def test_counter_scaling_and_unscheduled_event(self):
        counts = {name: {"value": 10, "enabled_ns": 20, "running_ns": 10} for name in
                  ("branches", "branch_misses", "cache_references", "cache_misses")}
        def process():
            return subprocess.CompletedProcess([], 0,
                stdout=json.dumps({"checksum": 1, "elapsed_ns": 1, "order": [0], "path": []}),
                stderr="__GRAPH_PERF__=" + json.dumps(counts) + "\n__AL_PEAK_RSS_KIB__=1\n")
        with mock.patch.object(graph_bench.subprocess, "run", return_value=process()):
            result = graph_bench.sample(["fake"], "launcher", True, {"checksum": 1, "order": [0], "path": []})
        self.assertEqual(result["counters"]["cache_misses"]["scaled"], 20)
        counts["branches"]["running_ns"] = 0
        with mock.patch.object(graph_bench.subprocess, "run", return_value=process()):
            with self.assertRaisesRegex(ValueError, "invalid branches counter"):
                graph_bench.sample(["fake"], "launcher", True, {"checksum": 1, "order": [0], "path": []})
        del counts["cache_misses"]
        with mock.patch.object(graph_bench.subprocess, "run", return_value=process()):
            with self.assertRaisesRegex(ValueError, "incomplete hardware counters"):
                graph_bench.sample(["fake"], "launcher", True, {"checksum": 1, "order": [0], "path": []})


class GraphCrossLanguageTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("AGENTLANG"), "requires the shared benchmark container")
    def test_all_ports_and_algorithms_at_two_sizes(self):
        command = [sys.executable, "-IB", str(HERE / "graph/graph_bench.py"),
                   "--sizes", "16", "100", "--rounds", "1"]
        report = json.loads(subprocess.check_output(command, text=True))
        self.assertEqual(len(report["results"]), 10)
        for name, result in report["results"].items():
            mode, size = name.split("/")
            expected = oracle.solve(int(size), mode)
            self.assertEqual(result["expected_checksum"], expected["checksum"])
            self.assertEqual(result["expected_order_length"], len(expected["order"]))
            self.assertEqual(result["expected_path_length"], len(expected["path"]))
            self.assertEqual(set(result["implementations"]), set(graph_bench.IMPLEMENTATIONS))
            for language, data in result["implementations"].items():
                with self.subTest(case=name, language=language):
                    run, = data["runs"]
                    self.assertEqual(run["checksum"], expected["checksum"])
                    self.assertEqual(run["order_length"], len(expected["order"]))
                    self.assertEqual(run["path_length"], len(expected["path"]))
                    self.assertGreater(run["elapsed_ns"], 0)
                    self.assertGreater(run["peak_rss_kib"], 0)
                    self.assertIsNone(run["counters"])


if __name__ == "__main__":
    unittest.main()
