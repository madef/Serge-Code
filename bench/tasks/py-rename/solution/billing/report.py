from . import totals


def monthly_report(invoices):
    """Sum of the totals of several invoices, each a list of lines."""
    return round(sum(totals.compute_total(lines) for lines in invoices), 2)


def tax_free(lines):
    return totals.compute_total(lines, tax_rate=0)
