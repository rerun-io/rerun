---
title: Component value encoding
---

Blueprints and view queries use the same JSON encoding for a single component instance.
The Web Viewer API returns decoded values, not JSON text.
Most values follow their Arrow datatype: lists become arrays, structs become objects keyed by field name, and a null value becomes `null`.
For example, one `Points3D:positions` instance is an array such as `[1, 2, 3]`.

## Integers

Integers within JavaScript’s safe integer range are `number` values; larger or smaller integers are `bigint` values.
The same field can have either type depending on its value.
For integer arithmetic, `BigInt(value)` handles both.
`JSON.stringify` throws on `bigint`, but {@link WebViewer.setBlueprint} accepts it directly.

## Special representations

- **Colors:** `"#rrggbb"` for opaque colors, or `"#rrggbbaa"` when the alpha channel is not fully opaque.
- **IDs:** UUIDs are hyphenated strings; row and chunk IDs are strings of 32 hexadecimal digits.
- **Enums:** A known variant is its name, such as `"Horizontal"`; an unknown variant keeps its integer value.
- **Unions:** A variant with data is an object such as `{ "CursorRelative": -100 }`; a variant without data is a string such as `"Infinite"`. A null marker is `null`.
