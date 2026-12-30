import unittest

from billing.invoice import Invoice
from billing.report import monthly_report, tax_free


class BillingTest(unittest.TestCase):
    def test_invoice(self):
        self.assertEqual(Invoice("Ada", [(10, 2), (5, 1)]).total(), 30.0)

    def test_report(self):
        self.assertEqual(monthly_report([[(10, 1)], [(20, 1)]]), 36.0)

    def test_tax_free(self):
        self.assertEqual(tax_free([(10, 3)]), 30)


if __name__ == "__main__":
    unittest.main()
