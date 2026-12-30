import unittest

from tmpl import render


class BasicTest(unittest.TestCase):
    def test_variable(self):
        self.assertEqual(render("Hello {{ name }}!", {"name": "Ada"}), "Hello Ada!")


if __name__ == "__main__":
    unittest.main()
