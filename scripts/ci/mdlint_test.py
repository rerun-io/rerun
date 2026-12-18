from __future__ import annotations

import unittest

from mdlint import (  # type: ignore[import-not-found]
    Error,
    check_empty_link_targets,
    check_picture_elements,
    check_upcoming_asset_links,
)

UPCOMING_PATH = "docs/content/changelog/upcoming/feature.md"
GITHUB_ATTACHMENT = "https://github.com/user-attachments/assets/01234567-89ab-cdef-0123-456789abcdef"


class UpcomingAssetLinksTest(unittest.TestCase):
    def check(self, content: str, path: str = UPCOMING_PATH) -> list[Error]:
        errors: list[Error] = []
        check_upcoming_asset_links(path, content, errors)
        return errors

    def assert_rejected(self, content: str) -> None:
        errors = self.check(content)

        self.assertEqual(len(errors), 1)
        self.assertEqual(errors[0].code, "E006")
        self.assertIn("upcoming/feature.md:1", errors[0].render(UPCOMING_PATH, content))

    def test_rejects_standalone_urls(self) -> None:
        lines = [
            "https://static.rerun.io/demo.mp4",
            "> https://static.rerun.io/demo.mp4",
            "- https://static.rerun.io/demo.mp4",
        ]
        for line in lines:
            with self.subTest(line=line):
                self.assert_rejected(line)

    def test_rejects_standalone_github_attachment(self) -> None:
        self.assert_rejected(f"{GITHUB_ATTACHMENT}\n")

    def test_rejects_embedded_github_attachment(self) -> None:
        self.assert_rejected(f"![Demo]({GITHUB_ATTACHMENT})\n")

    def test_rejects_github_asset_url_forms(self) -> None:
        urls = [
            "https://github.com/rerun-io/rerun/assets/49431240/1c75b816-7e3e-4882-9ee6-ba124c00d73c",
            "https://user-images.githubusercontent.com/123/456/demo.mp4",
            "https://private-user-images.githubusercontent.com/123/456/demo.mp4?token=secret",
        ]
        for url in urls:
            with self.subTest(url=url):
                self.assert_rejected(f'<video src="{url}"></video>\n')

    def test_accepts_named_markdown_link(self) -> None:
        self.assertEqual(self.check("[Documentation](https://rerun.com/docs)\n"), [])

    def test_accepts_embedded_permanent_asset(self) -> None:
        content = '<video controls src="https://static.rerun.io/demo.mp4"></video>\n'
        self.assertEqual(self.check(content), [])

    def test_ignores_code_fences_and_html_comments(self) -> None:
        content = f"""```md
{GITHUB_ATTACHMENT}
```

<!--
{GITHUB_ATTACHMENT}
-->
"""
        self.assertEqual(self.check(content), [])

    def test_checks_visible_content_next_to_html_comment(self) -> None:
        self.assert_rejected(f"{GITHUB_ATTACHMENT} <!-- explanation -->\n")

    def test_only_checks_upcoming_changelog_entries(self) -> None:
        path = "docs/content/changelog/changeset-0-35.md"
        self.assertEqual(self.check(f"{GITHUB_ATTACHMENT}\n", path), [])


class EmptyLinkTargetsTest(unittest.TestCase):
    def check(self, content: str) -> list[str]:
        errors: list[Error] = []
        check_empty_link_targets(content, errors)
        return [error.code for error in errors]

    def test_rejects_empty_targets(self) -> None:
        for content in ["See [the example]().\n", "Our [`clap`]() integration.\n", "[x]( )\n"]:
            with self.subTest(content=content):
                self.assertEqual(self.check(content), ["E007"])

    def test_accepts_filled_targets(self) -> None:
        self.assertEqual(self.check("See [the example](https://rerun.com).\n"), [])

    def test_ignores_code(self) -> None:
        content = "Call `handlers[name]()` first.\n\n```py\nhandlers[name]()\n```\n"
        self.assertEqual(self.check(content), [])


if __name__ == "__main__":
    unittest.main()


class PrecedingBlankLineTest(unittest.TestCase):
    def check(self, content: str) -> list[Error]:
        errors: list[Error] = []
        check_picture_elements(content, errors)
        return errors

    def test_rejects_picture_after_text(self) -> None:
        errors = self.check('Some text:\n<picture><img src="a.svg"></picture>\n')
        self.assertEqual([error.code for error in errors], ["E002"])

    def test_accepts_picture_after_blank_line(self) -> None:
        self.assertEqual(self.check('Some text:\n\n<picture><img src="a.svg"></picture>\n'), [])

    def test_accepts_picture_inside_figure(self) -> None:
        content = """Some text.

<figure>
<figcaption>Caption</figcaption>
<picture><img src="a.svg"></picture>
</figure>
"""
        self.assertEqual(self.check(content), [])
