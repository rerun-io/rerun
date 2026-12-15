# Design guidelines
Guidelines for UI design, covering GUI, CLI, documentation, log messages, etc

## Text
#### Sentences
Short, single-sentence text do NOT end in a period in the UI.

Multi-sentence text ALWAYS ends in a period.

#### Quotation marks

Put the surrounding sentence’s punctuation after the closing quotation mark.
Keep punctuation that belongs to the quoted text inside the quotation marks.

> Ask “Why is this view empty?”.

#### Casing
We prefer normal casing, and avoid Title Casing.

We only use Title Casing for company and product names (Rerun, Rerun Viewer, Discord, …), but NOT for concepts like “container”, “view”, etc.

#### Examples
Good: `log("File saved")`

Bad: `log("file saved.")`

#### Dashes
Use a spaced em dash (` — `) for parenthetical breaks in prose (docs, comments, log messages, UI text).

Avoid:
- Unspaced em dashes (`word—word`) — add spaces around the em dash. <!-- NOLINT -->
- En dashes (`–`) used as sentence punctuation — use an em dash instead.

En dashes are reserved for numeric/range expressions (`2020–2025`, `pp. 10–15`, `~3–4 GiB`).

#### Lists in prose
Use the Oxford comma: in a list of three or more items, put a comma before the final `and` or `or`.

Good: `Log images, point clouds, and tensors.`

Bad: `Log images, point clouds and tensors.`

If an item contains its own list, restructure the sentence so each list has one clear end.

#### Byte sizes
Use binary units (`KiB`, `MiB`, `GiB`, `TiB`) for sizes of memory, files, and buffers.
Do not use the decimal units (`KB`, `MB`, `GB`, `TB`), because people read them as either base 1000 or base 1024.

In Rust, format byte sizes with `re_format::format_bytes` instead of dividing by hand.
Exact byte counts (`expected 4 bytes, got 3`) are fine as they are.
Rates (`MB/s`, `Mbit/s`) may keep their decimal units.

Good: `Pipeline budget: 1.5 GiB`

Bad: `Pipeline budget: 1536MB` <!-- NOLINT -->

#### Line breaks in markdown
Write one sentence per line in markdown files (`.md`, docs, READMEs, agent guides).
Markdown joins consecutive non-empty lines into a single paragraph, so this does not affect rendering — but it produces much cleaner diffs.
Each edited sentence shows up as a single changed line, instead of reflowing an entire paragraph.

Use a blank line between paragraphs as usual.

### Buttons

When a button action requires more input after pressing, suffix it with `…`.

Good: `Save recording…` (leads to a save-dialog)

## GUI labels

We do not use a colon suffix for labels in front of a value.

Good: `Color 🔴`

Bad: `Color: 🔴`

## Cursors

Show `CursorIcon::PointingHand` only on links and on clickable things that do not look like buttons (e.g. cards); buttons, menu items, and collapsing headers keep the default cursor, since their hover highlight already shows they are clickable.
