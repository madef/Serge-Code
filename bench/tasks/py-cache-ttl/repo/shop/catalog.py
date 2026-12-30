from . import api


class Catalog:
    def price(self, sku):
        return api.fetch_price(sku)

    def total(self, basket):
        """Total in cents of a basket given as {sku: quantity}."""
        return sum(api.fetch_price(sku) * quantity for sku, quantity in basket.items())
