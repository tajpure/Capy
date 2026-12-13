"""Bounded macOS release benchmark. Run cargo build --release --locked first.

Uses only generated text, a disposable HOME, a random test key, and stdio.
Prints JSON Lines. Each client has one outstanding call, with a 15s deadline.
"""
import asyncio
import json
import math
import os
from pathlib import Path
import resource
import secrets
import shutil
import subprocess
import tempfile
import time
from contextlib import AsyncExitStack, asynccontextmanager

BIN = Path(__file__).resolve().parents[1] / "target/release/capy"
CLOCK = time.perf_counter
CANARY = "校验标记青竹"
COMMON = "进度跟踪"
RARE = "海棠归档校对"
MIX = ["indexed", "detail", "resume", "indexed", "miss"] * 3 + [
    "common", "detail", "indexed", "short_miss", "resume"
]


def log(**fields):
    print(json.dumps(fields, ensure_ascii=False), flush=True)


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def child_cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def summarize(samples):
    ordered = sorted(samples)
    return dict(n=len(samples), **{
        name: round(ordered[math.ceil(len(samples) * p) - 1] * 1000, 3)
        for name, p in (("p50_ms", .50), ("p95_ms", .95), ("p99_ms", .99), ("max_ms", 1))
    })


def marker(i):
    return f"ticket{i:07d}end"


def record(i, base):
    ts = base + i * 30
    app = f"Editor{i % 12:02}"
    return dict(id=i, source_type="screen", app_name=app, app_bundle_id=f"test.{app}",
                started_at=ts, ended_at=ts + 25, token_estimate=75,
                window_title=f"模块评审 {i % 100}", url=None, context_anchor=f"git:project{i % 120}",
                content=f"{marker(i)} {CANARY} {COMMON} {RARE if i == 317 else ''} "
                        f"检查任务状态 {i} build {i * 7919:x} 文件更新，回归结果整理。"
                        " Compare local notes, review pending changes and verify next steps.")


def request(kind, i, base):
    if kind == "detail":
        return "read_session_detail", {"session_id": i}, marker(i)
    if kind == "resume":
        return "resume_context", {"topic": marker(i), "lookback_days": 30}, f"session_id={i}]"
    if kind == "timeline":
        date = time.strftime("%Y-%m-%d", time.localtime(base + i * 30))
        return "get_timeline_overview", {"date": date}, f"session_ids=[{i}]"
    if kind == "rare_limit1":
        return "search_memory", {"query": RARE, "time_range": "all", "limit": 1}, "session_id=317]"
    query, expected = {
        "indexed": (marker(i), f"session_id={i}]"),
        "common": (COMMON, "session_id="),
        "common_short": (COMMON[-2:], "session_id="),
        "rare3": (RARE[:3], "session_id=317]"),
        "rare": (RARE, "session_id=317]"),
        "short_miss": ("雪豹", "No matching"),
        "miss": ("unlistedterm", "No matching"),
    }[kind]
    return "search_memory", {"query": query, "time_range": "all"}, expected


class Bench:
    def __init__(self, root):
        self.root = root
        self.data = root / "data"
        self.cmd = [BIN, "--config", root / "config.toml", "--data-dir", self.data]
        self.env = dict(HOME=str(root), TMPDIR=str(root), PATH="/usr/bin:/bin",
                        CAPY_DB_KEY=secrets.token_hex(32))
        self.base = int(time.time()) - 60001 * 30
        self.rows = 0

    def cli(self, *args):
        result = subprocess.run([*self.cmd, *args, "--json"], env=self.env,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                timeout=120, check=True)
        return json.loads(result.stdout)

    def batch(self, first, last):
        path = self.root / f"{first}.jsonl"
        with path.open("w", encoding="utf8") as f:
            for i in range(first, last + 1):
                print(json.dumps(record(i, self.base), ensure_ascii=False), file=f)
        return path

    def grow(self, size):
        path = self.batch(self.rows + 1, size)
        start = CLOCK()
        count = self.cli("import", path)["imported_sessions"]
        elapsed = CLOCK() - start
        check(count == size - self.rows, "partial import")
        self.rows = size
        path.unlink()
        check(self.cli("privacy", "inventory")["inventory"]["sessions"] == size, "wrong count")
        db = self.data / "capy.db"
        log(stage="import", rows=size, added=count, seconds=round(elapsed, 3),
            rows_per_s=round(count / elapsed), db_bytes=db.stat().st_size)
        check(CANARY.encode() not in db.read_bytes(), "plaintext canary in DB")

    @asynccontextmanager
    async def client(self):
        p = await asyncio.create_subprocess_exec(*self.cmd, "mcp", env=self.env,
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, limit=4 << 20)
        seq = 0

        async def call(kind, i, paused=False):
            nonlocal seq
            seq += 1
            name, args, expected = request(kind, i, self.base)
            msg = dict(jsonrpc="2.0", id=seq, method="tools/call",
                       params=dict(name=name, arguments=args))
            line = json.dumps(msg).encode() + b"\n"
            start = CLOCK()
            p.stdin.write(line)
            await p.stdin.drain()
            reply = json.loads(await asyncio.wait_for(p.stdout.readline(), 15))
            elapsed = CLOCK() - start
            check(reply["id"] == seq and reply["result"]["isError"] == paused, str(reply)[:300])
            content = reply["result"]["content"]
            body = content[0]["text"]
            if paused:
                check(len(content) == 1 and "paused" in body and CANARY not in body
                      and marker(i) not in body and "session_id" not in body, "pause failed")
            else:
                check(expected in body, f"{kind}: {expected} missing from {body[:200]}")
            return elapsed

        try:
            await call("detail", 317)
            yield p.pid, call
        finally:
            p.stdin.close()
            try:
                await asyncio.wait_for(p.wait(), 5)
            except asyncio.TimeoutError:
                p.kill()
                await p.wait()
                raise
            check(p.returncode == 0, "MCP process exited abnormally")

    async def latency(self):
        async with self.client() as (_, call):
            for kind in ("indexed", "miss", "detail", "resume", "common", "common_short", "short_miss",
                         "rare3", "rare_limit1", "rare"):
                await call(kind, 317)
                samples = [await call(kind, 1 + (i * 7919) % self.rows) for i in range(100)]
                log(stage=kind, rows=self.rows, **summarize(samples))

    async def load(self, n, write=False, requests=200):
        batch = self.batch(self.rows + 1, self.rows + 5000) if write else None
        cpu = child_cpu()
        async with AsyncExitStack() as stack:
            clients = [await stack.enter_async_context(self.client()) for _ in range(n)]
            if write:
                for paused in (True, False):
                    result = self.cli("privacy", "pause" if paused else "resume")
                    check(result["mcp_paused"] == paused, "incorrect pause status")
                    for kind in ("indexed", "detail", "resume", "timeline"):
                        await asyncio.gather(*(call(kind, 317, paused) for _, call in clients))
                log(stage="privacy", clients=n, checks=n * 8)

            async def worker(index, call):
                samples = []
                for j in range(requests):
                    i = 1 + ((index * requests + j) * 7919) % self.rows
                    samples.append(await call(MIX[(j + index) % len(MIX)], i))
                return samples

            start = CLOCK()
            jobs = asyncio.gather(*(worker(k, call) for k, (_, call) in enumerate(clients)))
            if write:
                # Readers may now finish before the bulk transaction commits.
                # Verify actual overlap and time each workload independently.
                def import_batch():
                    with subprocess.Popen([*self.cmd, "import", batch, "--json"], env=self.env,
                                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) as p:
                        launched = CLOCK()
                        try:
                            output, _ = p.communicate(timeout=120)
                        except subprocess.TimeoutExpired:
                            p.kill()
                            p.wait()
                            raise
                        check(p.returncode == 0, "parallel import failed")
                        return launched, CLOCK(), json.loads(output)

                writer = asyncio.create_task(asyncio.to_thread(import_batch))
            samples = sum(await jobs, [])
            elapsed = CLOCK() - start
            if write:
                launched, finished, result = await writer
                check(result["imported_sessions"] == 5000 and launched < start + elapsed,
                      "no write overlap")
                if requests > 200:
                    check(finished < start + elapsed, "readers finished before commit")
                log(stage="parallel_import", added=5000, seconds=round(finished - start, 3),
                    overlap_s=round(min(start + elapsed, finished) - launched, 3))
            rss = subprocess.check_output(["ps", "-o", "rss=", "-p",
                                           ",".join(str(pid) for pid, _ in clients)])
            sizes = [int(v) for v in rss.split()]
            check(len(sizes) == n, "missing MCP process")
            if write:
                await asyncio.gather(*(call("indexed", self.rows + 5000) for _, call in clients))
        log(stage="mixed", rows=self.rows, clients=n, write=write, seconds=round(elapsed, 3),
            qps=round(len(samples) / elapsed, 2), end_rss_kib=sizes,
            phase_child_cpu_s=round(child_cpu() - cpu, 3), **summarize(samples))
        if write:
            self.rows += 5000

    def recovery(self):
        path = self.batch(self.rows + 1, self.rows + 5000)
        wal = self.data / "capy.db-wal"
        baseline = wal.stat().st_size if wal.exists() else 0
        with subprocess.Popen([*self.cmd, "import", path, "--json"], env=self.env,
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as p:
            deadline = CLOCK() + 15
            interrupted = False
            try:
                while p.poll() is None and CLOCK() < deadline:
                    if wal.exists() and wal.stat().st_size > baseline + 65536:
                        interrupted = True
                        p.kill()
                        break
                    time.sleep(.002)
            finally:
                if p.poll() is None:
                    p.kill()
                p.wait()
            check(interrupted and p.returncode == -9, "no interrupted WAL write")
        check(CANARY.encode() not in wal.read_bytes(), "plaintext canary in WAL")
        start = CLOCK()
        count = self.cli("privacy", "inventory")["inventory"]["sessions"]
        check(count == self.rows, "unexpected session count after interruption")
        log(stage="reopen", rows=count, ms=round((CLOCK() - start) * 1000, 2))
        check(self.cli("import", path)["imported_sessions"] == 5000, "retry failed")
        check(self.cli("import", path)["skipped_duplicates"] == 5000, "dedup failed")
        self.rows += 5000
        out = self.root / "export.jsonl"
        self.cli("export", "--format", "jsonl", "--output", out)
        seen = set()
        with out.open(encoding="utf8") as f:
            for line in f:
                item = json.loads(line)
                i = item["id"]
                check(1 <= i <= self.rows and i not in seen, "unexpected id")
                check(all(item[k] == v for k, v in record(i, self.base).items()), f"changed row {i}")
                seen.add(i)
        check(len(seen) == self.rows, "incomplete export")
        log(stage="verified_export", rows=len(seen), duplicates_skipped=5000)


async def main():
    with tempfile.TemporaryDirectory(prefix="capy-load-") as tmp:
        check(shutil.disk_usage(tmp).free > 1 << 30, "need at least 1 GiB free")
        bench = Bench(Path(tmp))
        for size in (1000, 10000, 50000):
            bench.grow(size)
            await bench.latency()
        for n in (1, 4, 8, 16):
            await bench.load(n)
        await bench.load(8, write=True)
        bench.recovery()
        async with bench.client() as (_, call):
            await call("indexed", bench.rows)
        # Repeat on a fresh copy so reads span both sides of the commit.
        with tempfile.TemporaryDirectory(prefix="capy-overlap-") as extra:
            sustained = Bench(Path(extra))
            sustained.grow(50000)
            await sustained.load(8, write=True, requests=1000)
        log(stage="done", rows=bench.rows)


if __name__ == "__main__":
    asyncio.run(main())
