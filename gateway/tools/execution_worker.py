"""One outbound Baize execution slot, backed by a non-root Docker sandbox."""
import argparse
import asyncio
import json
import os
from pathlib import Path
import re
import signal
import shutil
import sys
from urllib.parse import urlsplit
from uuid import UUID

from websockets.asyncio.client import connect
from websockets.exceptions import InvalidStatus, WebSocketException


class DirectConnection(connect):
    # Never forward the execution credential to a redirect target.
    def process_redirect(self, exc):
        return exc


def docker_command(args, scope=None):
    name = f"baize-{args.pool}-{args.name}"
    volume = name
    if scope is not None:
        owner, thread = scope
        volume = f"baize-private-{args.pool}-{owner}-{thread}"
    mount = f"type=volume,source={volume},target=/work"
    if args.volume_driver:
        # The driver is operator configuration. Assignment data only supplies UUIDs.
        if scope is None or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,127}", args.volume_driver):
            raise ValueError("Invalid private volume driver")
        mount += f",volume-driver={args.volume_driver}"
    cmd = [
        "docker", "run", "--rm", "-i", "--name", name, "--pull=never",
        "--user", "1000:1000", "--read-only", "--cap-drop=ALL",
        "--security-opt=no-new-privileges", "--pids-limit=256",
        "--memory", args.memory, "--cpus", str(args.cpus),
        "--tmpfs", "/tmp:rw,nosuid,nodev,size=256m,mode=1777",
        "--network", args.network,
        "--mount", mount,
        "--mount", f"type=bind,source={args.codex},target=/usr/local/bin/codex,readonly",
    ]
    if args.config:
        cmd.extend(["--mount", f"type=bind,source={args.config},target=/work/.codex/config.toml,readonly"])
    return [*cmd, args.image]


async def bridge(ws, args):
    scope = None
    if not args.legacy:
        assignment = json.loads(await ws.recv())
        if not isinstance(assignment, dict) or set(assignment) != {"owner", "thread"}:
            raise ValueError("Expected sandbox assignment")
        scope = (UUID(assignment["owner"]), UUID(assignment["thread"]))
    proc = await asyncio.create_subprocess_exec(
        *docker_command(args, scope), stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        limit=32 * 1024 * 1024,
    )

    async def requests():
        async for frame in ws:
            # Exactly one RPC message per line.
            value = json.loads(frame)
            if not isinstance(value, dict):
                raise ValueError("Invalid RPC frame")
            proc.stdin.write(json.dumps(value, ensure_ascii=False).encode() + b"\n")
            await proc.stdin.drain()

    async def responses():
        while line := await proc.stdout.readline():
            await ws.send(line.decode().rstrip("\r\n"))

    tasks = [asyncio.create_task(requests()), asyncio.create_task(responses())]
    try:
        done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        for task in done:
            task.result()
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 5)
        except asyncio.TimeoutError:
            proc.terminate()
            await proc.wait()


def host_sample():
    memory = {}
    for line in Path("/proc/meminfo").read_text().splitlines():
        key, value = line.split(":", 1)
        if key in ("MemTotal", "MemAvailable"):
            memory[key] = int(value.split()[0]) // 1024
    data = [os.cpu_count() or 1, round(os.getloadavg()[0], 2),
            memory["MemTotal"], memory["MemAvailable"], shutil.disk_usage("/").free // 1048576]
    return b"bz1:" + json.dumps(data, separators=(",", ":")).encode()


async def report_metrics(ws):
    while True:
        try:
            payload = await asyncio.to_thread(host_sample)
            if len(payload) <= 125:
                await ws.ping(payload)
        except (KeyError, ValueError, OSError):
            pass  # Monitoring is optional. Keep the independent transport heartbeat.
        await asyncio.sleep(15)


async def run(args, token):
    uri = f"{args.gateway.rstrip('/')}/api/v1/workers/execute/{args.pool}/{args.name}"
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, asyncio.current_task().cancel)
    headers = {"Authorization": "Bearer " + token}
    if not args.legacy:
        headers["X-Baize-Sandbox"] = "turn-v1"
    while True:
        try:
            async with DirectConnection(
                uri, additional_headers=headers,
                proxy=None, ping_interval=10, ping_timeout=15, max_size=32 * 1024 * 1024,
            ) as ws:
                metrics = asyncio.create_task(report_metrics(ws))
                try:
                    await bridge(ws, args)
                finally:
                    metrics.cancel()
                    await asyncio.gather(metrics, return_exceptions=True)
        except InvalidStatus as exc:
            if exc.response.status_code == 400:
                sys.exit("Check sandbox mode: use --legacy only for shared pools")
            if exc.response.status_code in (401, 403):
                sys.exit("Execution credential rejected")
            print("Upgrade failed", exc.response.status_code, file=sys.stderr)
        except (OSError, WebSocketException, asyncio.TimeoutError) as exc:
            print("Worker connection lost", type(exc).__name__, file=sys.stderr)
        await asyncio.sleep(3)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--legacy", action="store_true", help="Use only with older shared pools")
    parser.add_argument("--gateway", required=True)
    parser.add_argument("--pool", type=UUID, required=True)
    parser.add_argument("--name", required=True)
    parser.add_argument("--codex", required=True, type=Path)
    parser.add_argument("--image", default="baize-worker:local")
    parser.add_argument("--config", type=Path)
    parser.add_argument("--volume-driver", help="Docker volume driver for private workspaces")
    parser.add_argument("--cpus", type=float, default=1)
    parser.add_argument("--memory", default="1g")
    parser.add_argument("--network", default="none")
    args = parser.parse_args()
    if args.volume_driver is not None and (args.legacy or not re.fullmatch(
        r"[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,127}", args.volume_driver
    )):
        parser.error("Use a valid volume driver with private pools only")
    url = urlsplit(args.gateway)
    local = url.hostname in ("127.0.0.1", "localhost", "::1")
    if not url.hostname or url.username or url.query or url.fragment or (
        url.scheme != "wss" and not (url.scheme == "ws" and local)
    ):
        parser.error("Use wss:// or loopback ws://")
    if not re.fullmatch("[a-zA-Z0-9_-]{1,64}", args.name):
        parser.error("Invalid worker name")
    if not 0 < args.cpus <= 256 or not re.fullmatch("[1-9][0-9]*[mMgG]", args.memory):
        parser.error("Invalid CPU or memory limit")
    if args.network == "host" or not re.fullmatch("[a-zA-Z0-9_.-]+", args.network):
        parser.error("Use none or a dedicated network")
    if not re.fullmatch("[a-zA-Z0-9][a-zA-Z0-9_./:@-]*", args.image):
        parser.error("Invalid image")
    for key in ("codex", "config"):
        path = getattr(args, key)
        if path is not None:
            if not path.is_file() or "," in str(path.resolve()):
                parser.error(f"Invalid {key} path")
            setattr(args, key, path.resolve())
    token = os.environ.pop("WORKER_EXECUTION_TOKEN", "")
    if not token.startswith("exec_"):
        parser.error("Set WORKER_EXECUTION_TOKEN")
    try:
        asyncio.run(run(args, token))
    except (KeyboardInterrupt, asyncio.CancelledError):
        pass


if __name__ == "__main__":
    main()
