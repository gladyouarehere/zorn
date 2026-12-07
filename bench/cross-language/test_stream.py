"""Cross-language checks for the streaming text and HTTP comparison."""
import os
from pathlib import Path
import tempfile
import unittest

import stream_bench as bench


class StreamTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get('AGENTLANG'), 'requires the shared benchmark image')
    def test_all_adapters_check_valid_and_invalid_input(self):
        with tempfile.TemporaryDirectory(prefix='stream-test-') as tmp:
            directory = Path(tmp)
            commands, _ = bench.build(directory)
            self.assertEqual(len(commands), 11)
            fixture, output = directory / 'input', directory / 'output'
            bench.verify(commands, fixture, output)
            for workload, generator in bench.WORKLOADS.items():
                data, expected = generator(bench.corpus.SIZES[0])
                self.assertEqual(len(data), bench.corpus.SIZES[0])
                fixture.write_bytes(data)
                for label, command in commands.items():
                    with self.subTest(workload=workload, label=label):
                        bench.invoke(command, workload, fixture, output, 2, expected)


if __name__ == '__main__':
    unittest.main()
