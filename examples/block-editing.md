# Block editing

Move through this file with `j` and `k`. Only the part under the cursor turns
into Markdown source; everything around it stays rendered.

## Lists

- **Bold** item with `inline code`
- Item with a [link](https://github.com/samkaveh/rivas)
  - A nested item reveals *on its own*
  - And so does its sibling
- [x] A finished task
- [ ] An open task

1. First step
2. Second step, with ~~a correction~~
3. Third step

## Tables

One row at a time, including the header and the alignment line.

| Fruit      | Quantity |    Notes    |
|:-----------|---------:|:-----------:|
| **Apple**  |        3 |   *crisp*   |
| Pear       |       12 |    ripe     |
| Fig        |        7 | `seasonal`  |

## Block quotes

> A quote with **several** parts reveals one of them at a time.
>
> - A quoted *list item*
> - Another one
>
> > A quote inside the quote.

## Footnotes

Footnotes work the same way.[^1]

[^1]: Move here to see the **source** of this note.

## Code

The sample files in [`code/`](code/) show the scope marker, folding (`za`,
`zM`, `zR`), motions (`]f`, `[f`, `]c`) and text objects (`dif`, `yac`, `vis`).

- [Rust](code/shop.rs)
- [Python](code/shop.py)
- [JavaScript](code/shop.js)
- [TypeScript](code/shop.ts)
