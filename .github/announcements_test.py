import importlib.util
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "announcements_route", Path(__file__).resolve().parents[1] / "packaging/announcements/route.py"
)
route = importlib.util.module_from_spec(spec)
spec.loader.exec_module(route)
MAX_BYTES, PATH, make_handler = route.MAX_BYTES, route.PATH, route.make_handler


class AnnouncementsRoute(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.file = Path(directory.name) / "feed.json"
        self.file.write_bytes(b'{"payload":"one"}')
        self.app = make_handler(self.file, lambda _env, start: start("202 Accepted", []) or [])

    def request(self, method="GET", path=PATH, etag=""):
        captured = []
        response = self.app(
            {"REQUEST_METHOD": method, "PATH_INFO": path, "HTTP_IF_NONE_MATCH": etag},
            lambda status, headers: captured.extend((status, dict(headers))),
        )
        return (*captured, b"".join(response))

    def test_conditional_get_and_atomic_feed_replacement(self):
        status, headers, body = self.request()
        self.assertEqual(status, "200 OK")
        self.assertEqual(body, self.file.read_bytes())
        status, _, body = self.request(etag="W/" + headers["ETag"])
        self.assertEqual((status, body), ("304 Not Modified", b""))
        replacement = self.file.with_suffix(".new")
        replacement.write_bytes(b'{"payload":"two"}')
        replacement.replace(self.file)
        status, second, _ = self.request(etag=headers["ETag"])
        self.assertEqual(status, "200 OK")
        self.assertNotEqual(second["ETag"], headers["ETag"])

    def test_only_exact_path_and_get_and_bounded_body(self):
        self.assertEqual(self.request("POST", "/v1/updates/check")[0], "202 Accepted")
        self.assertEqual(self.request("POST")[0], "405 Method Not Allowed")
        self.file.write_bytes(b"a" * MAX_BYTES)
        self.assertEqual(self.request()[0], "200 OK")
        self.file.write_bytes(b"a" * (MAX_BYTES + 1))
        self.assertEqual(self.request()[0], "503 Service Unavailable")
        self.file.unlink()
        self.assertEqual(self.request()[0], "503 Service Unavailable")
