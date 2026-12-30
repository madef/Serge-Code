"""Stand-in for a slow price service."""

PRICES = {"apple": 120, "pear": 150, "plum": 90}
calls = []


class UnknownSku(Exception):
    pass


def fetch_price(sku):
    """Price in cents. Slow in real life: every call counts."""
    calls.append(sku)
    if sku not in PRICES:
        raise UnknownSku(sku)
    return PRICES[sku]
