// Open with `rivas examples/code/shop.js`, then try `za`, `]f` and `vis`.

class Shop {
  constructor(items) {
    this.items = items;
  }

  price(quantity) {
    if (quantity > 10) {
      const bulk = quantity * 9;
      return bulk - 5;
    } else {
      return quantity * 10;
    }
  }

  total() {
    return this.items.reduce((sum, item) => {
      return sum + this.price(item.quantity);
    }, 0);
  }
}

function describe(item) {
  switch (item.quantity) {
    case 0:
      return `${item.name} is sold out`;
    case 1:
      return `only one ${item.name} left`;
    default:
      return `${item.name} is in stock`;
  }
}

const load = async (url) => {
  try {
    const response = await fetch(url);
    return new Shop(await response.json());
  } catch (error) {
    console.error(error);
    return new Shop([]);
  }
};

const shop = new Shop([{ name: "apple", quantity: 12 }]);
shop.items.forEach((item) => console.log(describe(item)));
console.log(`total: ${shop.total()}`);
