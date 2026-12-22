# Seedling care

A short guide to raising **tomato seedlings**, written in *plain Markdown*. Read it
in the terminal, edit it in place, or open it in the browser with `rivas serve`.

| Week | Light | Water | Goal |
|:-----|------:|:-----:|:-----|
| 1 | 16 h | mist | first leaves |
| 3 | 14 h | 40 ml | sturdy stem |
| 6 | 12 h | 80 ml | move outside |

```mermaid
flowchart LR
  A[Sow] --> B[Sprout] --> C{Two leaves?}
  C -->|yes| D[Repot]
  C -->|no| B
```

## How fast do they grow?

Growth starts slowly, then levels off at the full height $H$:

$$
h(t) = \frac{H}{1 + e^{-k(t - t_0)}}
$$

- [x] Fill trays with seed compost
- [x] Sow two seeds per cell
- [ ] Thin to the stronger one[^1]

> Turn the trays every day, or the stems lean towards the window.

```python
def watering(week: int) -> int:
    """Millilitres per plant and day."""
    return min(20 * week, 80)
```

[^1]: Snip the weaker seedling, don't pull it.
