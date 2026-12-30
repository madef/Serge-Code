import unittest
from unittest import mock

from shop import api
from shop.catalog import Catalog


class HiddenTest(unittest.TestCase):
    def setUp(self):
        api.calls.clear()
        self.time = 1000.0
        patcher = mock.patch("shop.clock.now", lambda: self.time)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.addCleanup(api.PRICES.update, dict(api.PRICES))

    def test_second_call_is_cached(self):
        catalog = Catalog()
        self.assertEqual(catalog.price("apple"), 120)
        self.assertEqual(catalog.price("apple"), 120)
        self.assertEqual(api.calls, ["apple"])

    def test_entry_expires(self):
        catalog = Catalog(ttl=10)
        catalog.price("apple")
        self.time += 9
        catalog.price("apple")
        self.assertEqual(len(api.calls), 1)
        self.time += 2
        api.PRICES["apple"] = 130
        self.assertEqual(catalog.price("apple"), 130)
        self.assertEqual(len(api.calls), 2)

    def test_default_ttl_is_60(self):
        catalog = Catalog()
        catalog.price("pear")
        self.time += 59
        catalog.price("pear")
        self.assertEqual(len(api.calls), 1)
        self.time += 2
        catalog.price("pear")
        self.assertEqual(len(api.calls), 2)

    def test_invalidate_one(self):
        catalog = Catalog()
        catalog.price("apple")
        catalog.price("pear")
        catalog.invalidate("apple")
        catalog.price("apple")
        catalog.price("pear")
        self.assertEqual(api.calls, ["apple", "pear", "apple"])

    def test_invalidate_all(self):
        catalog = Catalog()
        catalog.price("apple")
        catalog.price("pear")
        catalog.invalidate()
        catalog.price("apple")
        catalog.price("pear")
        self.assertEqual(len(api.calls), 4)

    def test_errors_are_not_cached(self):
        catalog = Catalog()
        with self.assertRaises(api.UnknownSku):
            catalog.price("kiwi")
        api.PRICES["kiwi"] = 200
        self.assertEqual(catalog.price("kiwi"), 200)
        del api.PRICES["kiwi"]

    def test_total_uses_the_cache(self):
        catalog = Catalog()
        catalog.price("apple")
        self.assertEqual(catalog.total({"apple": 2, "plum": 1}), 330)
        self.assertEqual(catalog.total({"apple": 1}), 120)
        self.assertEqual(api.calls, ["apple", "plum"])

    def test_two_catalogs_do_not_share(self):
        Catalog().price("apple")
        Catalog().price("apple")
        self.assertEqual(len(api.calls), 2)


if __name__ == "__main__":
    unittest.main()
