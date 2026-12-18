# Docs diagrams

Every diagram in the docs is generated from Python by this script, in one style: the style of the product visuals on rerun.com.

- `diagrams.py` has one function per diagram, listed in `DIAGRAMS`, and `diagrams_db.py` has those of the product introduction and the Rerun DB pages, listed in `DB_DIAGRAMS`.
  These are the files to edit.
- `diagram.py` has the primitives a diagram is drawn with: nodes, groups, arrows, labels, icons, and marks that stand for data (bars, dots, ticks).
- `style.py` has the colors, type and sizes.
  They mirror `src/lib/ds/styles/visuals.css` in the `landing` repository, so change both together.
- `fonts/` holds Geist and Geist Mono (SIL Open Font License), embedded in every SVG so it renders in the website's fonts wherever it is shown.
  They are the Latin subsets the website serves (`static/fonts/` in `landing`), of Geist 1.800 and Geist Mono 1.701 from <https://github.com/vercel/geist-font>.
  A character outside the subset falls back to another font, so the script warns about labels that use one.

## The style

A diagram has a transparent background and no frame, so it sits in the page like its text.
The page sets the space around it (`.prose img` in the website's `prose.css`), so a diagram has no padding of its own.
It is drawn for the dark docs page, and the website inverts `img.diagram` on light pages.

- Lay diagrams out by hand, on an 8 px grid where you can.
  There is no automatic layout.
- The content is at most 744 px wide, which fits the docs prose column.
  The docs show diagrams at their intrinsic size, so the same number is the same size in every diagram.
- A diagram wider than about 400 px is hard to read on a phone.
  Give it a narrower layout in `d.compact`, which phones get instead: the embed becomes a `<picture>`, and `--fix` keeps both in step.
- Labels are in sentence case.
  Text in backticks is code, and a line starting with `~` is muted.
- Shapes carry meaning: a rectangle is a component or a step, a cylinder is a store, a page is a file, a parallelogram is an input or an output, and a hexagon is an entity path.
  Groups are unfilled frames.
  A process is a brighter frame, labelled in full text color, around the groups and nodes that run in it.
  A dotted group is a level between a process and its nodes, such as a connection, for diagrams that need three levels.
  A dashed outline or line marks a node or an arrow as optional.
- A diagram is gray.
  Color goes on the one or two things the diagram is there to point at, and nothing else.
- Colors come from `ACCENTS` in `style.py`, the brand colors of the website: green, sky, yellow, purple, blue and red.
  Red reads as an error, so keep it for errors.
- A color means the same thing across a set of diagrams.
  Reuse a meaning from this list, and add one here when you introduce it:

  | Color | Meaning | Where |
  | --- | --- | --- |
  | sky (`ROW_ID`) | Row IDs | Every diagram that draws the parts of a chunk as marks |
  | purple (`INDEX`) | Index columns, timelines and times | The same |
  | green (`COMPONENT`) | Component data | The same |
  | purple (`RERUN`) | What Rerun runs | The Rerun DB pages (`diagrams_db.py`) |
  | green (`YOURS`) | What you run: your deployment, storage and clients | The same |
  | sky, green, yellow (`ENTITY_TONES`) | One entity path each | The tiered-indexing chunk tables |

  The parts of a chunk are the one exception to the rule of one or two colors.
  Text and arrows that feed a colored part take its color: `{purple:42}` in a label, `tone=INDEX` on an arrow.
  Use the constants, not the color names, so a meaning can be recolored in one place.

The script warns when a label does not fit its node, when an arrow label leaves too short a stub, and when a diagram is too wide.

## Add or change a diagram

1. Edit or add a function in `diagrams.py` or `diagrams_db.py`, and list a new one in `DIAGRAMS` or `DB_DIAGRAMS`.
2. Render it to PNG and look at it:
   ```sh
   uv run --no-project --with resvg-py --with fonttools --with brotli \
       python scripts/docs_diagrams --png --only <name> --out /tmp/docs_diagrams
   ```
   The PNG needs no browser.
   Fix every warning the script prints.
3. Upload the SVG to static.rerun.io and point the docs at it:
   ```sh
   pixi run docs-diagrams --upload --fix --only <name>
   ```
   `--fix` rewrites the URL of every existing embed of the diagram.
   For a new diagram, paste the printed embed into the page: an `<img>`, or a `<picture>` when the diagram has a compact layout.
   To give it a caption, wrap it in a `<figure>` with a `<figcaption>`.
   `--only` takes a diagram's name; a compact layout comes with its diagram.
   Uploading needs GCS credentials, see `scripts/upload_image.py`.
4. `pixi run docs-diagrams --check` runs in CI.
   It fails when the docs embed a diagram that is not what its source generates, or a D2 diagram.

The URL of a diagram is the SHA-1 of its SVG, so an unchanged diagram keeps its URL, and the check needs no network.
