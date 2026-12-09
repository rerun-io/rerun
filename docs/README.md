# Documentation system

Source for https://www.rerun.io/docs and related API reference sites.

## Sites overview

| Site       | URL                          | Content source (this repo)     | Build tool                                      |
|------------|------------------------------|--------------------------------|-------------------------------------------------|
| Main docs  | `rerun.io/docs`              | `docs/content/`                | [landing](https://github.com/rerun-io/landing) (Vercel) |
| Python API | `ref.rerun.io/docs/python/`  | Docstrings in `rerun_py/`      | MkDocs + mkdocstrings                           |
| C++ API    | `ref.rerun.io/docs/cpp/`     | `///` comments in `rerun_cpp/` | Doxygen                                         |
| JS API     | `ref.rerun.io/docs/js/`      | Source in `rerun_js/`          | TypeDoc                                         |
| Rust API   | `docs.rs/rerun`              | `///` comments in `crates/`    | docs.rs (automatic on publish)                  |

The main docs site is rendered by a **separate repository** ([rerun-io/landing](https://github.com/rerun-io/landing)) deployed on Vercel. It reads `docs/content/` from this repo at the commit specified by the `RELEASE_COMMIT` env var (normally pointing at the `docs-latest` branch). To preview the main docs site locally you need to clone the `landing` repo and follow its setup instructions. PRs in this repo that touch `docs/content/` automatically get a Vercel preview deployment link posted as a PR comment.

## Key commands

```
pixi run py-docs-serve       # Serve Python API docs locally (hot-reload)
pixi run py-docs-build       # Build Python API docs
pixi run -e cpp cpp-docs     # Build C++ API docs (output: rerun_cpp/docs/html/)
pixi run js-docs             # Build JS API docs
pixi run js-docs-serve       # Serve JS docs locally
pixi run codegen             # Regenerate type reference docs (+ all SDK code) from re_type_definitions
pixi run man                 # Regenerate CLI reference at docs/content/reference/cli.md
pixi run search-index        # Build Meilisearch search index
pixi run mdlint              # Lint markdown files
pixi run link-check          # Check for broken links
```

## Main docs site (`docs/content/`)

Markdown files with YAML frontmatter, organized hierarchically.
The guide sections have two levels: each is a sidebar label (its page has `nav_label: true`, and the site sends its URL to its first page), and every page sits directly under one. Reference, Changelog and Development keep their deeper trees.

```
docs/content/
  index.md                        # Entry point, redirects to getting-started
  getting-started/                # What is Rerun, quickstart, install, project setup, how Rerun works
  data-model/                     # Chunks, recordings, entities, timelines, components and archetypes, query semantics, transforms, RRD format
  rerun-db/                       # Rerun DB: what it is, and running it for a team (storage, access, scale)
  log/                            # Logging: tutorial, sending data, partial updates and clears, custom data and types, sinks and operating modes, remote viewing, video and audio
  convert/                        # Data conversion: importing files and importers, MCAP, LeRobot, URDF, MJCF, chunk processing, lenses
  visualize/                      # Visualization: the Viewer UI, blueprints, customizing views, view types, performance, extending
  manage/                         # Data management: catalog object model, Rerun DB Local, datasets, layers, tables
  process/                        # Data processing: tutorial, dataframe queries, time alignment, images and video
  train/                          # Training: tutorial, dataloader, curating from time spans, dataset export
  agents/                         # Using Rerun with coding agents: agent panel, MCP server, skills
  integrations/                   # ROS 2, native loggers, notebooks, web embedding, sharing recordings
  reference/
    cli.md                        # Auto-generated (pixi run man)
    types/                        # Auto-generated type docs (pixi run codegen)
      archetypes/                 #   e.g. points3d.md
      components/                 #   e.g. position3d.md
      encodings/                  #   e.g. vec3d.md
      views/                      #   e.g. spatial3d_view.md
      _view_guides/               #   Hand-written guide text that codegen inlines into each view page
  development/                    # Contributor docs
  _redirects.yaml                 # URL redirect mappings (old path → new path)
```

### Language tabs

Prose that differs per language goes in tabs: wrap `#### Python`, `#### Rust` and `#### C++` sections (in that order) between `<!-- language-tabs -->` and `<!-- /language-tabs -->` lines.
The site shows one tab per heading and follows the reader's language choice, which code snippets share.
On GitHub and in the markdown export the sections read as plain headings.

### Frontmatter

Every page needs YAML frontmatter:

```yaml
---
title: Examples    # Required: navigation title
order: 6           # Required: sort order in navigation
description: …     # Optional: one-line summary for meta tags, link unfurls, and index cards (else the first paragraph, truncated)
index: true        # Optional: render a card grid of every child page that is not `hidden` or a `redirect`, from its title and description
sort_children: alphabetical  # Optional: sort child pages (and `index` cards) by title instead of `order`
cards: true        # Optional: render a top-level `- [Title](url) — Description` list as cards
redirect: <url>    # Optional: redirect to this URL
hidden: true       # Optional: hide from navigation
expand: true       # Optional: expand sub-items in nav
nav_label: true    # Optional: show a top-level page as a non-clickable sidebar label for its pages; its URL redirects to its first page
ogImageUrl: <url>  # Optional: open-graph thumbnail
keywords: a, b     # Optional: search terms (comma-separated or a list), not shown on the page
---
```

A guide section page (`nav_label: true`) sits at the top level of `docs/content/` and has frontmatter only: the site sends its URL to its first page, so it never shows a body.
Put a section's introduction on its first page instead, and link to the page that holds what you mean, not to the section.
On a landing page with child pages elsewhere, use `index: true` instead of a hand-written list of its child pages, which goes stale as pages are added or removed.

### Previewing and updating the live site

PRs that touch `docs/content/` automatically get a Vercel preview deployment (link posted as a PR comment). For a full local preview, clone the [landing](https://github.com/rerun-io/landing) repo.

Production deploys from the `docs-latest` branch, which each release force-pushes to the released commit.

- **Normal flow**: Merge to `main`; docs changes go live with the next release (weekly).
- **Urgent fixes**: A maintainer can cherry-pick the merged commit onto `docs-latest` by hand, which triggers a redeploy.
- Any commits only on `docs-latest` (not on `main`) will be lost on the next release.

### Redirects

`docs/content/_redirects.yaml` maps old URLs to new locations. CI validates these via `scripts/ci/check_doc_redirects.py`. For redirects that should appear in navigation, use markdown files with `redirect` frontmatter instead.

## Type reference docs (auto-generated)

The files in `docs/content/reference/types/` are **generated by codegen** - do not edit them directly.

```
re_type_definitions                  →  pixi run codegen  →  docs/content/reference/types/
(crates/build/re_type_definitions/                            + Rust/Python/C++ SDK code
 rerun/)
```

Documentation comes from the doc comments and attributes in `re_type_definitions`:
- `///` comments become the page description
- `\example archetypes/points3d_simple title="…" image="…" alt="…"` embeds snippet examples; `alt` describes the screenshot and falls back to the title
- `#[docs(category = "Spatial 3D")]` groups types in index pages
- `#[docs(view_types = "Spatial3DView, Spatial2DView")]` lists compatible views
- `#[docs(keywords = "graph, nodes, tree")]` adds hidden search keywords to the page frontmatter

The generator is at `crates/build/re_types_builder/src/codegen/docs/website.rs`.

## Code snippets

Multi-language code examples in `docs/snippets/all/`, organized by category:

```
docs/snippets/all/
  archetypes/
    points3d_simple.py       # Snippet files are flat per category,
    points3d_simple.rs       # named {snippet_name}.{py,rs,cpp}
    points3d_simple.cpp
  howto/
    load_urdf.py
  tutorials/
    rerobot_query.py         # Can have [section] markers for partial includes
  views/
    ...
```

Reference in any doc page with a line containing only:
```
snippet: archetypes/points3d_simple
```

This renders a tabbed code block with all available languages. Snippets can also be referenced from `re_type_definitions` via `\example archetypes/points3d_simple title="…" image="…" alt="…"`. Use `[section]` syntax to include only part of a snippet: `snippet: tutorials/rerobot_query[find_grasps]`.

Snippets are validated in CI via `docs/snippets/compare_snippet_output.py`, which builds and runs each snippet in all languages and compares their `.rrd` outputs.

### Screenshot links

Turn screenshots into links to the web viewer using `data-inline-viewer`:

```html
<picture data-inline-viewer="snippets/my-example">
  <img src="https://static.rerun.io/my_screenshot/abc123/full.png">
</picture>
```

Values: `examples/{NAME}` for examples, `snippets/{NAME}` for snippets.

## API reference docs

### Python (`ref.rerun.io/docs/python/`)

Built with MkDocs (config: `rerun_py/mkdocs.yml`). The `gen-files` plugin runs `rerun_py/docs/gen_common_index.py` at build time to generate index pages from the `rerun` package structure using griffe.

Preview locally: `pixi run py-docs-serve`

See `rerun_py/docs/writing_docs.md` for docstring conventions.

### C++ (`ref.rerun.io/docs/cpp/`)

Built with Doxygen (config: `rerun_cpp/docs/Doxyfile`). Requires the `cpp` pixi environment.

Build locally: `pixi run -e cpp cpp-docs` (output at `rerun_cpp/docs/html/index.html`)

See `rerun_cpp/docs/writing_docs.md` for comment conventions.

### JS (`ref.rerun.io/docs/js/`)

Built with TypeDoc via npm workspaces.

Build locally: `pixi run js-docs` / `pixi run js-docs-serve`

### Deployment

API docs are built and uploaded to Google Cloud Storage (`gs://rerun-docs/docs/{python,cpp,js}/{version}/`) by `.github/workflows/reusable_deploy_docs.yml`. Each release creates a versioned copy and updates the `stable` alias.

## Search index

The search at `rerun.io/docs` is powered by Meilisearch. The index is built by `pixi run search-index build`, which ingests content from docs pages, Python/Rust API docs, and code examples. This runs in CI on pushes to `docs-latest` (see `.github/workflows/on_push_docs.yml`). It requires a nightly Rust toolchain for rustdoc JSON output.
