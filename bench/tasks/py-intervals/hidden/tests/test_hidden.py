import unittest

from intervals.core import merge, total_length
from intervals.schedule import free_slots


class HiddenTest(unittest.TestCase):
    def test_merge_unsorted(self):
        self.assertEqual(merge([(10, 12), (1, 3), (2, 4)]), [(1, 4), (10, 12)])

    def test_merge_touching(self):
        self.assertEqual(merge([(1, 3), (3, 5)]), [(1, 5)])

    def test_merge_nested(self):
        self.assertEqual(merge([(1, 10), (2, 3)]), [(1, 10)])

    def test_merge_does_not_change_its_input(self):
        given = [(5, 6), (1, 2)]
        merge(given)
        self.assertEqual(given, [(5, 6), (1, 2)])

    def test_total_length(self):
        self.assertEqual(total_length([(1, 10), (2, 3), (10, 12)]), 11)

    def test_free_unsorted_and_touching(self):
        self.assertEqual(free_slots([(700, 760), (600, 700)], 480, 1080), [(480, 600), (760, 1080)])

    def test_meeting_after_the_day(self):
        self.assertEqual(free_slots([(600, 660), (1200, 1300)], 480, 1080), [(480, 600), (660, 1080)])

    def test_meeting_before_the_day(self):
        self.assertEqual(free_slots([(300, 400), (500, 540)], 480, 1080), [(480, 500), (540, 1080)])

    def test_meeting_over_the_end(self):
        self.assertEqual(free_slots([(1000, 1200)], 480, 1080), [(480, 1000)])

    def test_meeting_over_the_start(self):
        self.assertEqual(free_slots([(400, 500)], 480, 1080), [(500, 1080)])

    def test_full_day(self):
        self.assertEqual(free_slots([(0, 1440)], 480, 1080), [])

    def test_no_meeting(self):
        self.assertEqual(free_slots([], 480, 1080), [(480, 1080)])


if __name__ == "__main__":
    unittest.main()
