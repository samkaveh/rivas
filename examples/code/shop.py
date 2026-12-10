"""Open with `rivas examples/code/shop.py`, then try `za`, `]f` and `vis`."""

from dataclasses import dataclass


@dataclass
class Item:
    name: str
    quantity: int


class Shop:
    def __init__(self, items):
        self.items = items

    def price(self, quantity):
        if quantity > 10:
            bulk = quantity * 9
            return bulk - 5
        elif quantity > 0:
            return quantity * 10
        else:
            return 0

    def total(self):
        total = 0
        for item in self.items:
            total += self.price(item.quantity)
        return total

    @staticmethod
    def load(path):
        try:
            with open(path) as file:
                lines = file.read().splitlines()
        except FileNotFoundError:
            return Shop([])
        else:
            return Shop([Item(line, 1) for line in lines])


if __name__ == "__main__":
    shop = Shop([Item("apple", 12)])
    print(f"total: {shop.total()}")
