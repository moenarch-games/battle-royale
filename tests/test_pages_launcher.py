"""Keep the published Pages entry aimed at the shared, serverless MMORPG practice mode."""

from html.parser import HTMLParser
from pathlib import Path
import unittest


SITE = "https://moenarch-games.github.io/fantasy-arena/"
TARGET = "https://moenarch-games.github.io/mmorpg/?activity=battle-royale"
ENTRY = Path(__file__).resolve().parents[1] / "pages" / "index.html"


class LauncherParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.links = []
        self.active_href = None
        self.scripts = 0
        self.files = []
        self.meta = {}

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "a":
            self.active_href = attrs.get("href")
            self.links.append([self.active_href, ""])
        elif tag == "script":
            self.scripts += 1
        elif tag == "img":
            self.files.append(attrs["src"])
        elif tag == "link" and attrs.get("rel") == "icon":
            self.files.append(attrs["href"])
        elif tag == "meta":
            self.meta[attrs.get("property") or attrs.get("name")] = attrs.get("content")

    def handle_data(self, data):
        if self.active_href is not None:
            self.links[-1][1] += data

    def handle_endtag(self, tag):
        if tag == "a":
            self.active_href = None


class PagesLauncherTest(unittest.TestCase):
    def setUp(self):
        self.page = ENTRY.read_text(encoding="utf-8")
        self.parser = LauncherParser()
        self.parser.feed(self.page)

    def test_practice_uses_shared_pages_client_without_a_host(self):
        self.assertIn('name="viewport"', self.page)
        self.assertEqual(self.parser.links[0], [TARGET, "Play practice"])
        # The other links lead to the guide and the sources, never into a second client.
        for href, _ in self.parser.links[1:]:
            self.assertTrue(href.startswith("https://github.com/moenarch-games/"), href)
        self.assertNotIn("arenaServer=", self.page)
        self.assertEqual(self.parser.scripts, 0)

    def test_icon_and_pictures_are_published_with_the_page(self):
        preview = self.parser.meta["og:image"]
        self.assertTrue(preview.startswith(SITE), preview)
        for name in [*self.parser.files, preview.removeprefix(SITE)]:
            self.assertTrue((ENTRY.parent / name).is_file(), f"pages/{name} is missing")


if __name__ == "__main__":
    unittest.main()
