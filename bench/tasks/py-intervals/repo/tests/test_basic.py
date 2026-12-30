import unittest

from intervals.core import merge
from intervals.schedule import free_slots


class BasicTest(unittest.TestCase):
    def test_merge_overlap(self):
        self.assertEqual(merge([(1, 5), (3, 8)]), [(1, 8)])

    def test_free_slots_simple(self):
        self.assertEqual(free_slots([(600, 660)], 480, 1080), [(480, 600), (660, 1080)])


if __name__ == "__main__":
    unittest.main()
