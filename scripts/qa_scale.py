"""Compare resume_context routes on the same hot stdio connection. Requires a release build."""
import asyncio
import json
from pathlib import Path
import shutil
import tempfile
import time

from stress import Bench, CLOCK, check, log, marker, summarize


async def compare(b):
    child = await asyncio.create_subprocess_exec(
        *b.cmd, "mcp", env=b.env, stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, limit=4 << 20)
    try:
        seq = 0
        samples = {key: [] for key in ("topic", "source_topic", "latest")}
        for i in range(51):
            row = 1 + (i * 7919) % b.rows
            app = f"Editor{row % 12:02}"
            params = {
                "topic": dict(topic=marker(row)),
                "source_topic": dict(topic=marker(row), source_app=app),
                "latest": dict(source_app=app),
            }
            order = list(params)
            for route in order[i % 3:] + order[:i % 3]:
                seq += 1
                args = dict(**params[route], lookback_days=30)
                body = dict(jsonrpc="2.0", id=seq, method="tools/call",
                            params=dict(name="resume_context", arguments=args))
                wire = json.dumps(body).encode() + b"\n"
                start = CLOCK()
                child.stdin.write(wire)
                await child.stdin.drain()
                line = await asyncio.wait_for(child.stdout.readline(), 15)
                reply = json.loads(line)
                elapsed = CLOCK() - start
                check(reply["id"] == seq and not reply["result"]["isError"], "MCP error")
                expected = b.rows - (b.rows - row) % 12 if route == "latest" else row
                check(marker(expected) in reply["result"]["content"][0]["text"],
                      f"wrong {route} result for {expected}")
                if i:
                    samples[route].append(elapsed)
        for route, times in samples.items():
            log(stage="resume_route", rows=b.rows, route=route, **summarize(times))
    finally:
        child.stdin.close()
        try:
            await asyncio.wait_for(child.wait(), 5)
        except asyncio.TimeoutError:
            child.kill()
            await child.wait()
            raise
        check(child.returncode == 0, "abnormal MCP exit")


async def main():
    with tempfile.TemporaryDirectory(prefix="capy-scale-") as tmp:
        check(shutil.disk_usage(tmp).free > 1 << 30, "need 1 GiB of free space")
        b = Bench(Path(tmp))
        b.base = int(time.time()) - 80001 * 30
        for size in (1000, 10000, 50000, 80000):
            b.grow(size)
            await compare(b)
        for n in (8, 16, 32):
            await b.load(n, requests=200)
        log(stage="done", rows=b.rows)


if __name__ == "__main__":
    asyncio.run(main())
