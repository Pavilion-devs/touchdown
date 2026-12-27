"""Takes orders on port 80, and answers each with its number once PostgreSQL has it on the disk. It also says which server
this is, by a word that differs between two starts, and who asked."""
import http.server

import psycopg2

START = open("/proc/sys/kernel/random/boot_id").read().strip()


class Orders(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        with psycopg2.connect("dbname=postgres") as database, database.cursor() as cursor:
            cursor.execute("insert into orders (note) values (md5(random()::text)) returning id")
            number = b"%d" % cursor.fetchone()[0]
        self.send_response(200)
        self.send_header("Content-Length", str(len(number)))
        self.send_header("X-Start", START)
        self.send_header("X-From", self.client_address[0])
        self.end_headers()
        self.wfile.write(number)

    def do_GET(self):
        self.send_response(200)
        self.end_headers()

    def log_message(self, *_):
        pass


class Shop(http.server.ThreadingHTTPServer):
    # With the usual 5, some of eight clients have to knock twice, and wait a second for that.
    request_queue_size = 128


Shop(("0.0.0.0", 80), Orders).serve_forever()
