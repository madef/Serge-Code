import unittest

from shop.catalog import Catalog


class CatalogTest(unittest.TestCase):
    def test_price(self):
        self.assertEqual(Catalog().price("apple"), 120)

    def test_total(self):
        self.assertEqual(Catalog().total({"apple": 2, "plum": 1}), 330)


if __name__ == "__main__":
    unittest.main()
