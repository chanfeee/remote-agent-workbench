"""Loopback TCP proxy that assigns each connection to the next SSH node."""

import asyncio
from itertools import cycle
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import time


LOOPBACK = "127.0.0.1"


async def forward(reader, writer):
    while data := await reader.read(65536):
        writer.write(data)
        await writer.drain()
    writer.write_eof()


async def serve(port, backends):
    nodes = cycle(backends)

    async def handle(client_reader, client_writer):
        upstream = None
        tasks = []
        try:
            server_reader, upstream = await asyncio.open_connection(LOOPBACK, next(nodes))
            tasks = [
                asyncio.create_task(forward(client_reader, upstream)),
                asyncio.create_task(forward(server_reader, client_writer)),
            ]
            await asyncio.gather(*tasks)
        except OSError as error:
            print(f"SSH proxy connection closed: {error}", file=sys.stderr, flush=True)
        finally:
            for task in tasks:
                task.cancel()
            if upstream:
                upstream.close()
            client_writer.close()
            await asyncio.gather(*tasks, return_exceptions=True)

    async with await asyncio.start_server(handle, LOOPBACK, port) as server:
        print(server.sockets[0].getsockname()[1], flush=True)
        await server.serve_forever()


def start(root, token, port, backends):
    log = root / "proxy.log"
    with log.open("w") as stderr:
        child = subprocess.Popen(
            [sys.executable, str(Path(__file__).resolve()), token, str(port), *map(str, backends)],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=stderr, start_new_session=True,
        )
    try:
        with child.stdout:
            readable, _, _ = select.select([child.stdout], [], [], 5)
            line = child.stdout.readline() if readable else b""
        if not line:
            raise RuntimeError(f"SSH proxy failed to start\n{log.read_text()}")
        return child, int(line)
    except BaseException:
        child.terminate()
        child.wait(timeout=5)
        raise


def running(pid, token):
    result = subprocess.run(
        ["ps", "-p", str(pid), "-o", "command="], capture_output=True, text=True,
    )
    return result.returncode == 0 and f"{Path(__file__).resolve()} {token} " in result.stdout


def stop(pid, token, child):
    if child is not None:
        child.terminate()
        child.wait(timeout=5)
    elif running(pid, token):
        os.kill(pid, signal.SIGTERM)
        for _ in range(50):
            if not running(pid, token):
                return
            time.sleep(0.1)
        raise RuntimeError(f"SSH proxy PID {pid} did not stop")


if __name__ == "__main__":
    _, _, port, *backends = sys.argv
    asyncio.run(serve(int(port), list(map(int, backends))))
