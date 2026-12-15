"""Report Linux host metrics for one registered environment. No command channel."""
import argparse
import http.client
import json
import os
from pathlib import Path
import shutil
import socket
import sys
import time
from urllib.parse import urlsplit


def snapshot(port, disk):
    mem = {}
    for line in Path("/proc/meminfo").read_text().splitlines():
        key, value = line.split(":", 1)
        if key in ("MemTotal", "MemAvailable"):
            mem[key] = int(value.split()[0]) // 1024
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2):
            reachable = True
    except OSError:
        reachable = False
    return {
        "cores": os.cpu_count() or 1,
        "load_one": os.getloadavg()[0],
        "memory_total_mb": mem["MemTotal"],
        "memory_available_mb": mem["MemAvailable"],
        "disk_free_mb": shutil.disk_usage(disk).free // 1048576,
        "service_reachable": reachable,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gateway", required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--disk", default="/")
    parser.add_argument("--once", action="store_true")
    args = parser.parse_args()
    url = urlsplit(args.gateway)
    local = url.hostname in ("localhost", "127.0.0.1", "::1")
    if not url.hostname or url.username or url.query or url.fragment or (
        url.scheme != "https" and not (local and url.scheme == "http")
    ):
        parser.error("Use an HTTPS gateway URL or local HTTP for testing")
    if not 1 <= args.port <= 65535:
        parser.error("Invalid local service port")
    token = os.environ.get("WORKER_MONITOR_TOKEN", "")
    if not token.startswith("worker_"):
        parser.error("Set WORKER_MONITOR_TOKEN")
    transport = http.client.HTTPSConnection if url.scheme == "https" else http.client.HTTPConnection
    while True:
        conn = transport(url.hostname, url.port, timeout=10)
        try:
            conn.request("POST", url.path.rstrip("/") + "/api/v1/workers/heartbeat",
                         json.dumps(snapshot(args.port, args.disk)),
                         {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
            status = conn.getresponse().status
            if status in (401, 403):
                sys.exit("Monitor token rejected")
            if status != 204:
                raise OSError(f"HTTP {status}")
        except (OSError, http.client.HTTPException) as exc:
            print(f"Heartbeat failed: {exc}", file=sys.stderr)
            if args.once:
                return 1
        finally:
            conn.close()
        if args.once:
            return 0
        time.sleep(30)


if __name__ == "__main__":
    sys.exit(main())
