"""Takes orders on port 80, and answers each with its number once PostgreSQL has it on the disk."""
import http.server

import psycopg2


class Orders(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        with psycopg2.connect("dbname=postgres") as database, database.cursor() as cursor:
            cursor.execute("insert into orders (note) values (md5(random()::text)) returning id")
            number = b"%d" % cursor.fetchone()[0]
        self.send_response(200)
        self.send_header("Content-Length", str(len(number)))
        self.end_headers()
        self.wfile.write(number)

    def do_GET(self):
        self.send_response(200)
        self.end_headers()

    def log_message(self, *_):
        pass


http.server.ThreadingHTTPServer(("0.0.0.0", 80), Orders).serve_forever()
