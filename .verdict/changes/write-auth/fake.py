"""fake.py PORT MODE STATUS LOG: a stand-in service on 127.0.0.1:PORT.

It appends each request ("METHOD PATH") to LOG and answers STATUS, with the
service's JSON error envelope, to everything but /__ready. MODE "echo" puts
the request's Authorization header in the error's message and request_id;
"record" answers a plain error.
"""
import http.server
import json
import sys

port, mode, status, log = int(sys.argv[1]), sys.argv[2], int(sys.argv[3]), sys.argv[4]
codes = {400: "bad_request", 401: "unauthorized", 403: "forbidden", 404: "not_found", 409: "conflict", 500: "internal"}


class H(http.server.BaseHTTPRequestHandler):
    def any(self):
        n = int(self.headers.get("content-length") or 0)
        if n:
            self.rfile.read(n)
        if self.path != "/__ready":
            with open(log, "a") as f:
                f.write(f"{self.command} {self.path}\n")
        auth = self.headers.get("authorization", "")
        msg = f"refused: {auth}" if mode == "echo" else "stand-in"
        body = json.dumps({"error": {"code": codes.get(status, "internal"), "message": msg,
                                     "request_id": f"rid {auth}"}}).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = do_PUT = do_DELETE = do_HEAD = any

    def log_message(self, *a):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
