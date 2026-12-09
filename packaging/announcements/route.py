"""A dependency-free WSGI adapter for the read-only announcements route."""

import hashlib
from pathlib import Path

PATH = "/v1/announcements"
MAX_BYTES = 128 * 1024


def make_handler(feed_path, downstream):
    """Mount only the exact path; all other requests go to the existing service."""
    file = Path(feed_path)

    def serve(environ, start_response):
        if environ.get("PATH_INFO") != PATH:
            return downstream(environ, start_response)
        if environ.get("REQUEST_METHOD") != "GET":
            start_response("405 Method Not Allowed", [("Allow", "GET"), ("Content-Type", "text/plain")])
            return []
        try:
            with file.open("rb") as stream:
                body = stream.read(MAX_BYTES + 1)
        except OSError:
            body = b""
        if not body or len(body) > MAX_BYTES:
            start_response("503 Service Unavailable", [("Cache-Control", "no-store"), ("Content-Type", "text/plain")])
            return []
        tag = '"' + hashlib.sha256(body).hexdigest() + '"'
        headers = [("ETag", tag), ("Cache-Control", "public, max-age=60")]
        tags = environ.get("HTTP_IF_NONE_MATCH", "").split(",")
        if any(value.strip().removeprefix("W/") in (tag, "*") for value in tags):
            start_response("304 Not Modified", headers)
            return []
        start_response("200 OK", headers + [
            ("Content-Type", "application/json"),
            ("Content-Length", str(len(body))),
        ])
        return [body]

    return serve
