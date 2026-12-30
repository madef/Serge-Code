from . import api, clock


class Catalog:
    def __init__(self, ttl=60):
        self.ttl = ttl
        self._cache = {}

    def price(self, sku):
        entry = self._cache.get(sku)
        if entry is not None and clock.now() - entry[1] < self.ttl:
            return entry[0]
        price = api.fetch_price(sku)
        self._cache[sku] = (price, clock.now())
        return price

    def invalidate(self, sku=None):
        if sku is None:
            self._cache.clear()
        else:
            self._cache.pop(sku, None)

    def total(self, basket):
        """Total in cents of a basket given as {sku: quantity}."""
        return sum(self.price(sku) * quantity for sku, quantity in basket.items())
