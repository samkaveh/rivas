// Open with `rivas examples/code/shop.ts`, then try `za`, `]f` and `]c`.

interface Item {
  name: string;
  quantity: number;
}

type Receipt = {
  total: number;
  lines: string[];
};

enum Stock {
  SoldOut,
  Low,
  Available,
}

export class Shop {
  constructor(private readonly items: Item[]) {}

  price(quantity: number): number {
    if (quantity > 10) {
      const bulk = quantity * 9;
      return bulk - 5;
    } else if (quantity > 0) {
      return quantity * 10;
    } else {
      return 0;
    }
  }

  stock(item: Item): Stock {
    if (item.quantity === 0) {
      return Stock.SoldOut;
    }
    return item.quantity < 4 ? Stock.Low : Stock.Available;
  }

  receipt(): Receipt {
    const lines: string[] = [];
    let total = 0;
    for (const item of this.items) {
      const price = this.price(item.quantity);
      lines.push(`${item.name}: ${price}`);
      total += price;
    }
    return { total, lines };
  }
}

const shop = new Shop([{ name: "apple", quantity: 12 }]);
console.log(shop.receipt());
