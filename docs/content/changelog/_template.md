---
title: "0.XX"
order: 0
hidden: true
---

<!--
══════════════════════════════════════════════════════════════════════════════
 RELEASE CHANGESET TEMPLATE — the curated part of the release notes.

 This file is NOT edited per PR. Instead, it is ASSEMBLED AT RELEASE TIME by an
 agent that merges every entry in `upcoming/` into the sections below, grouped by
 each entry's `type:` hint (`highlight` / `misc` / `breaking` / `feature`). See
 `upcoming/_template.md` for the per-PR entry format.

 When a release is assembled: copy this file to `changeset-0-XX.md`, set `title`
 to the version, and pick an `order` one lower than the previous release (lower
 order = newer = listed first). Then assemble `upcoming/` into it and empty the
 folder.

 Do this at assembly time, not ahead of it: `scripts/ci/check_changelog_redirect.py`
 requires the newest `changeset-0-xx.md` to be the one `changelog.md` redirects to,
 so a changeset for an unreleased version would fail CI.

 If a fix breaks compatibility for users of a public interface, include a `breaking` entry with migration steps.
 Non-breaking bug fixes (`🪳 bug`) and performance improvements (`📉 performance`) are auto-collected
 into CHANGELOG.md from PR titles and do NOT get an entry here.

 The release is BLOCKED until every `TODO(name)` below is resolved.
══════════════════════════════════════════════════════════════════════════════
-->

## Highlights

<!--
One `### <heading>` per flagship change.
Remove this section if there are no highlights.
-->

## New features

<!--
One `### <heading>` per feature in this section.
Explain what users can now do and why it matters in a few sentences, then link to the docs.
For new SDK functionality, also link to an example.
If possible, show the result with a screenshot, or use a short code snippet for an API change.
Include visual media for visual features.
Use permanent website assets with normal Markdown or HTML markup, not GitHub-hosted assets or bare URLs.
-->

<!--
### My new feature

Short description.

Docs: TODO(name): add docs link
Example: TODO(name): add example link
-->

## Other

<!--
Each miscellaneous entry is exactly one list item.
Do not add `###` headings or prose outside the list items.
-->

## Breaking changes

<!--
Kept last on purpose: the changelog leads with what's new for most readers, and
the detailed migration guides — only relevant to developers upgrading — sit at
the bottom.

One `### <heading>` per breaking change, each with a migration guide:
what changed, why it is OK, and the before/after the user needs to apply.
If there are none, write "None.".
-->

None.

---

Looking for an older release? See the [migration guides for 0.33 and earlier](../reference/migration.md).
