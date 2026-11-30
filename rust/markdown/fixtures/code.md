Code in five languages, highlighted as the Code tab's files are.

```rust
/// Adds one to every number.
fn bump(xs: &mut [u32]) -> usize {
    for x in xs.iter_mut() {
        *x += 1; // in place
    }
    xs.len()
}
```

```ts
interface Task {
  readonly key: string
  readonly number: number
}
export const label = (t: Task): string => `${t.key}-${t.number}`
```

```python
import re

def words(text: str) -> list[str]:
    """Every word, lower-cased."""
    return [w.lower() for w in re.findall(r"\w+", text)]
```

```go
package main

import "fmt"

func main() {
	for i := 0; i < 3; i++ {
		fmt.Printf("%d\n", i)
	}
}
```

```bash
#!/usr/bin/env bash
set -euo pipefail
for f in *.md; do
  echo "file: $f" >&2
done
```
