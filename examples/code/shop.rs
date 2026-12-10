//! Open with `rivas examples/code/shop.rs`, then try `za`, `]f` and `vis`.

struct Item {
    name: String,
    quantity: u32,
}

struct Shop {
    items: Vec<Item>,
}

impl Shop {
    fn price(&self, quantity: u32) -> u32 {
        if quantity > 10 {
            let bulk = quantity * 9;
            bulk - 5
        } else {
            quantity * 10
        }
    }

    fn total(&self) -> u32 {
        let mut sum = 0;
        for item in &self.items {
            sum += self.price(item.quantity);
        }
        sum
    }

    fn describe(&self, item: &Item) -> String {
        match item.quantity {
            0 => format!("{} is sold out", item.name),
            1..=3 => {
                let left = item.quantity;
                format!("only {left} of {} left", item.name)
            }
            _ => format!("{} is in stock", item.name),
        }
    }
}

fn main() {
    let shop = Shop {
        items: vec![Item {
            name: "apple".into(),
            quantity: 12,
        }],
    };
    for item in &shop.items {
        println!("{}", shop.describe(item));
    }
    println!("total: {}", shop.total());
}
