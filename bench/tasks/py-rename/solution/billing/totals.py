import warnings


def compute_total(lines, tax_rate=0.2):
    """Total of (unit_price, quantity) lines, tax included, rounded to cents."""
    net = sum(price * quantity for price, quantity in lines)
    return round(net * (1 + tax_rate), 2)


def calc_total(lines, tax_rate=0.2):
    """Deprecated: use compute_total."""
    warnings.warn("calc_total is deprecated, use compute_total", DeprecationWarning, stacklevel=2)
    return compute_total(lines, tax_rate=tax_rate)
