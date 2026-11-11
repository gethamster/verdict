"""drop-proxy.py --upstream URL --log FILE --port-file FILE

Like ../../lib/proxy.py, a plain HTTP proxy for one oss-verdict service on a
free local port, logging one JSON line per request. It loses one reply: the
first POST to /v1/runs is passed to --upstream and answered there, but the
proxy closes the client's connection without sending that reply on, and logs
the request with "dropped": true. Every other request, and every later POST,
is relayed whole.
"""
import argparse
import http.client
import json
import os
import socket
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
dropped = [False]
HOP = {"connection", "keep-alive", "transfer-encoding", "host", "content-length"}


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
        conn.close()
        with lock:
            drop = (self.command == "POST" and self.path.split("?")[0] == "/v1/runs"
                    and not dropped[0])
            if drop:
                dropped[0] = True
        if drop:
            self.close_connection = True
            try:
                self.connection.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        else:
            self.send_response(resp.status)
            for k, v in resp.getheaders():
                if k.lower() not in HOP:
                    self.send_header(k, v)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(data)
        rec = {"t": round(time.time(), 3), "method": self.command, "path": self.path,
               "status": resp.status, "dropped": drop}
        with lock, open(a.log, "a") as f:
            f.write(json.dumps(rec) + "\n")

    do_GET = do_POST = do_PUT = do_DELETE = do_HEAD = do_OPTIONS = do_PATCH = relay


srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(a.port_file + ".tmp", "w") as f:
    f.write(str(srv.server_address[1]))
os.replace(a.port_file + ".tmp", a.port_file)
srv.serve_forever()
