def calc_total(lines, tax_rate=0.2):
    """Total of (unit_price, quantity) lines, tax included, rounded to cents."""
    net = sum(price * quantity for price, quantity in lines)
    return round(net * (1 + tax_rate), 2)
