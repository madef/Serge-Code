import os
import re
import unittest
import warnings

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class HiddenTest(unittest.TestCase):
    def test_new_name(self):
        from billing.totals import compute_total
        self.assertEqual(compute_total([(10, 2), (5, 1)]), 30.0)
        self.assertEqual(compute_total([(10, 2)], tax_rate=0), 20)

    def test_new_name_from_the_package(self):
        import billing
        self.assertEqual(billing.compute_total([(1, 1)]), 1.2)
        self.assertIn("compute_total", billing.__all__)

    def test_old_name_still_works_and_warns(self):
        from billing.totals import calc_total
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            self.assertEqual(calc_total([(10, 2), (5, 1)]), 30.0)
            self.assertEqual(calc_total([(10, 2)], tax_rate=0), 20)
        self.assertTrue(any(issubclass(w.category, DeprecationWarning) for w in caught))

    def test_the_package_no_longer_uses_the_old_name(self):
        with warnings.catch_warnings():
            warnings.simplefilter("error", DeprecationWarning)
            from billing.invoice import Invoice
            from billing.report import monthly_report, tax_free
            invoice = Invoice("Ada", [(10, 2)])
            self.assertEqual(invoice.total(), 24.0)
            self.assertEqual(invoice.summary(), "Ada: 24.00")
            self.assertEqual(monthly_report([[(10, 1)]]), 12.0)
            self.assertEqual(tax_free([(10, 3)]), 30)

    def test_no_call_left_outside_totals(self):
        for name in ("invoice.py", "report.py"):
            with open(os.path.join(ROOT, "billing", name), encoding="utf-8") as handle:
                self.assertNotIn("calc_total", handle.read(), name)

    def test_readme_shows_the_new_name(self):
        with open(os.path.join(ROOT, "README.md"), encoding="utf-8") as handle:
            text = handle.read()
        self.assertIn("compute_total", text)
        self.assertIsNone(re.search(r"import calc_total", text))


if __name__ == "__main__":
    unittest.main()
