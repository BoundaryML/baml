class Item {
  id: int
  weight: int
}

function main() -> int {
  own xs: int[] = [];
  own items: Item[] = [];
  own seed = 7;
  for (own i = 0; i < 4000; i += 1) {
    seed = seed * 16807 % 2147483647;
    xs.push(seed % 1000);
    items.push(Item { id: i, weight: seed % 97 });
  }
  own acc = 0;
  for (own round = 0; round < 5; round += 1) {
    own k = round + 2;
    own scaled = xs.map((x: int) -> int { x * k + 1 });
    own kept = scaled.filter((x: int) -> bool { x % 3 != 0 });
    acc += kept.reduce((a: int, x: int) -> int { a + x }, 0);
    own hit = xs.find((x: int) -> bool { x == 990 + round });
    acc += hit ?? -1;
    own heavy = items.filter((it: Item) -> bool { it.weight > 40 + round });
    own weights = heavy.map((it: Item) -> int { it.weight * 2 + it.id % 7 });
    own total = 0;
    weights.for_each((w: int) -> void { total += w + round; });
    acc += total;
    own sorted = items.slice(round * 100, round * 100 + 400).sort_by(
      (a: Item, b: Item) -> baml.ops.Ordering {
        if (a.weight < b.weight) {
          baml.ops.Ordering.Less
        } else if (a.weight > b.weight) {
          baml.ops.Ordering.Greater
        } else {
          baml.ops.Ordering.Equal
        }
      }
    );
    acc += sorted[0].id + sorted[399].id * 3;
  }
  acc
}
