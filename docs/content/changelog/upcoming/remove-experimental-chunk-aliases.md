---
title: "Python: removed the deprecated `rerun.experimental` chunk API aliases"
type: breaking
---

### Python: removed the deprecated `rerun.experimental` chunk API aliases

The chunk API and readers moved out of `rerun.experimental` in 0.38, and the deprecated aliases are now gone.
Import them from `rerun.chunk` instead, and use `rerun.send_chunks` instead of `rerun.experimental.send_chunks`.

```python
# Before
from rerun.experimental import Chunk, RrdReader

# After
from rerun.chunk import Chunk, RrdReader
```
