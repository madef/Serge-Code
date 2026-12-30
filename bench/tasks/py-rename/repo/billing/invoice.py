from .totals import calc_total


class Invoice:
    def __init__(self, customer, lines):
        self.customer = customer
        self.lines = lines

    def total(self):
        return calc_total(self.lines)

    def summary(self):
        return f"{self.customer}: {calc_total(self.lines):.2f}"
