"""proxy.py --upstream URL --log FILE --port-file FILE

A plain HTTP proxy for one oss-verdict service, on a free local port (written
to --port-file once it listens). Every request is passed to --upstream as
sent (method, path, headers, body) and its reply back as received. Each one
appends a JSON line to --log, after the reply is sent: method, path, status,
and how many evidence records the reply holds (objects carrying
obligation_id, attempt_id and observation, wherever they sit in a JSON body).
"""
import argparse
import http.client
import json
import os
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ap = argparse.ArgumentParser()
ap.add_argument("--upstream", required=True)
ap.add_argument("--log", required=True)
ap.add_argument("--port-file", required=True)
a = ap.parse_args()
up = urllib.parse.urlsplit(a.upstream)
lock = threading.Lock()
HOP = {"connection", "keep-alive", "transfer-encoding", "host", "content-length"}


def evidence_rows(body):
    try:
        v = json.loads(body)
    except ValueError:
        return 0
    n = 0
    stack = [v]
    while stack:
        x = stack.pop()
        if isinstance(x, dict):
            if {"obligation_id", "attempt_id", "observation"} <= x.keys():
                n += 1
            stack.extend(x.values())
        elif isinstance(x, list):
            stack.extend(x)
    return n


class H(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def relay(self):
        length = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(length) if length else None
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
        conn = http.client.HTTPConnection(up.hostname, up.port, timeout=600)
        conn.request(self.command, self.path, body=body, headers=headers)
        resp = conn.getresponse()
        data = resp.read()
        self.send_response(resp.status)
        for k, v in resp.getheaders():
            if k.lower() not in HOP:
                self.send_header(k, v)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)
        conn.close()
        rec = {
            "t": round(time.time(), 3),
            "method": self.command,
            "path": self.path,
            "status": resp.status,
            "evidence_rows": evidence_rows(data),
        }
        with lock, open(a.log, "a") as f:
            f.write(json.dumps(rec) + "\n")

    do_GET = do_POST = do_PUT = do_DELETE = do_HEAD = do_OPTIONS = do_PATCH = relay


srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(a.port_file + ".tmp", "w") as f:
    f.write(str(srv.server_address[1]))
os.replace(a.port_file + ".tmp", a.port_file)
srv.serve_forever()
