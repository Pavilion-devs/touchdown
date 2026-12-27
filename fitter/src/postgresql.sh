#!/bin/sh
# Starts a cluster, such as 15-main, the way its service does, but ends as soon as PostgreSQL itself says that it is ready.
/usr/bin/pg_ctlcluster --skip-systemctl-redirect "$1" start &
while kill -0 $! 2> /dev/null; do
  # The first line of this file, which is new with every start, is the server's number. It runs in the folder of its data.
  # Not before `pg_ctl` has ended, as systemd only looks after a server that is its own child then.
  if read -r id < "/run/postgresql/$1.pid" && grep -q '^PPid:[[:space:]]*1$' "/proc/$id/status"; then
    case $(sed -n 8p "/proc/$id/cwd/postmaster.pid") in ready*) exit 0;; esac
  fi 2> /dev/null
  sleep 0.02
done
wait $!
