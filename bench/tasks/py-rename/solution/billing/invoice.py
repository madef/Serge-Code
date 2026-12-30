from .totals import compute_total


class Invoice:
    def __init__(self, customer, lines):
        self.customer = customer
        self.lines = lines

    def total(self):
        return compute_total(self.lines)

    def summary(self):
        return f"{self.customer}: {compute_total(self.lines):.2f}"
