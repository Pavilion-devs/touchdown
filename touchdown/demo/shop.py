"""The shop in the video: a page that orders all the time, and shows who confirmed each order.   shop.py FOLDER
Every answer says where the server runs, by what the machine calls itself, and at which address the visitor reached it. So the
page knows nothing about Touchdown, and only shows what it was told."""
import http.server
import json
import pathlib
import sys

import psycopg2

FOLDER = pathlib.Path(sys.argv[1])
START = pathlib.Path("/proc/sys/kernel/random/boot_id").read_text().strip()
MACHINE = pathlib.Path("/sys/class/dmi/id/sys_vendor").read_text().strip()
FILES = {"/": ("shop.html", "text/html; charset=utf-8"), "/type.woff2": ("type.woff2", "font/woff2")}


class Shop(http.server.BaseHTTPRequestHandler):
    def answer(self, kind, body, code=200):
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        with psycopg2.connect("dbname=postgres") as database, database.cursor() as cursor:
            cursor.execute("insert into orders (note) values ('rolls') returning id")
            number = cursor.fetchone()[0]
        up = float(pathlib.Path("/proc/uptime").read_text().split()[0])
        said = {"number": number, "machine": MACHINE, "start": START, "up": up, "at": self.connection.getsockname()[0]}
        self.answer("application/json", json.dumps(said).encode())

    def do_GET(self):
        name, kind = FILES.get(self.path, (None, None))
        if name:
            self.answer(kind, (FOLDER / name).read_bytes())
        else:
            self.answer("text/plain", b"There is no such page.\n", 404)

    def log_message(self, *_):
        pass


class Server(http.server.ThreadingHTTPServer):
    request_queue_size = 128


Server(("0.0.0.0", 80), Shop).serve_forever()
