"""Read the server-rendered HTML of one explicitly selected page."""
from html.parser import HTMLParser
import json
import sys
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, build_opener


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


class Outline(HTMLParser):
    def __init__(self):
        super().__init__()
        self.active = None
        self.title = ""
        self.headings = []

    def handle_starttag(self, tag, attrs):
        if tag in ("title", "h1", "h2", "h3", "h4", "h5", "h6"):
            self.active = tag
            self.parts = []

    def handle_data(self, data):
        if self.active:
            self.parts.append(data)

    def handle_endtag(self, tag):
        if self.active == tag:
            value = " ".join("".join(self.parts).split())
            if tag == "title":
                self.title = value
            else:
                self.headings.append({"level": int(tag[1]), "text": value})
            self.active = None


action, payload = sys.argv[1:]
url = json.loads(payload)["url"]
parsed = urlsplit(url)
if parsed.scheme not in ("http", "https") or parsed.username is not None:
    raise ValueError("Expected a public page URL without credentials")
with build_opener(NoRedirect).open(url, timeout=10) as page:
    if page.headers.get_content_type() != "text/html":
        raise ValueError("Expected HTML")
    data = page.read(2097153)
    if len(data) > 2097152:
        raise ValueError("Page exceeds 2 MiB")
    parser = Outline()
    parser.feed(data.decode(page.headers.get_content_charset() or "utf-8"))
    parser.close()
print(json.dumps({"title": parser.title} if action == "page title" else parser.headings))
