import json
import os
import subprocess
import sys
import tempfile
import unittest

TODO = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "todo.py")


def run(file, *args):
    return subprocess.run([sys.executable, TODO, "--file", file, *args], capture_output=True, text=True)


class HiddenTest(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.file = os.path.join(self.folder.name, "t.json")
        run(self.file, "add", "milk")
        run(self.file, "add", "bread, the good one")
        run(self.file, "add", "café")
        run(self.file, "done", "2")

    def tearDown(self):
        self.folder.cleanup()

    def test_json(self):
        out = run(self.file, "list", "--json")
        self.assertEqual(out.returncode, 0)
        self.assertEqual(json.loads(out.stdout), [
            {"id": 1, "title": "milk", "done": False},
            {"id": 2, "title": "bread, the good one", "done": True},
            {"id": 3, "title": "café", "done": False},
        ])

    def test_json_done(self):
        self.assertEqual([t["id"] for t in json.loads(run(self.file, "list", "--json", "--done").stdout)], [2])

    def test_json_pending(self):
        self.assertEqual([t["id"] for t in json.loads(run(self.file, "list", "--pending", "--json").stdout)], [1, 3])

    def test_text_filters(self):
        self.assertEqual(run(self.file, "list", "--done").stdout, "[x] 2 bread, the good one\n")
        self.assertEqual(run(self.file, "list", "--pending").stdout, "[ ] 1 milk\n[ ] 3 café\n")

    def test_text_unchanged(self):
        self.assertEqual(run(self.file, "list").stdout, "[ ] 1 milk\n[x] 2 bread, the good one\n[ ] 3 café\n")

    def test_both_filters_refused(self):
        self.assertEqual(run(self.file, "list", "--done", "--pending").returncode, 2)

    def test_json_empty(self):
        empty = os.path.join(self.folder.name, "none.json")
        self.assertEqual(json.loads(run(empty, "list", "--json").stdout), [])


if __name__ == "__main__":
    unittest.main()
