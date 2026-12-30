import os
import subprocess
import sys
import tempfile
import unittest

TODO = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "todo.py")


def run(file, *args):
    return subprocess.run([sys.executable, TODO, "--file", file, *args], capture_output=True, text=True)


class TodoTest(unittest.TestCase):
    def test_add_and_list(self):
        with tempfile.TemporaryDirectory() as folder:
            file = os.path.join(folder, "t.json")
            run(file, "add", "milk")
            run(file, "add", "bread")
            run(file, "done", "1")
            self.assertEqual(run(file, "list").stdout, "[x] 1 milk\n[ ] 2 bread\n")


if __name__ == "__main__":
    unittest.main()
