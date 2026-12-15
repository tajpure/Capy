"""Opt-in, live Codex integration trials. No model calls unless --live is given.

Use a local developer machine with Codex CLI logged in. Supply a private results
directory outside the test workspace. Never run against a user's capture store.
"""

import argparse
import csv
import hashlib
import json
import os
import secrets
import shutil
import signal
import subprocess
import tempfile
import time
from pathlib import Path

import just_now_extended as extended

ROOT = Path(__file__).resolve().parents[1]
CAPY = ROOT / "target/debug/capy"
CARDS = ROOT / "docs/just-now-pilot.zh-CN.csv"
MODEL = "gpt-6.3-astra"
# Experimental scheduling hint for ephemeral test threads only. The client
# and model still decide whether to call anything, and with which arguments.
EARLY_LOOKUP = (
    "When a request clearly needs saved cross-window context and lookup is allowed, "
    "make the scoped Capy call as soon as its scope is known, before optional "
    "progress messages and exploratory shell commands. Keep required checks and "
    "skill instructions. Skip lookup if the current chat or workspace suffices."
)
ACCESS = '''"""In-memory grants for connected clients."""

class Grants:
    def __init__(self):
        self.active = False

    def grant(self, client):
        self.active = True

    def revoke(self, client):
        self.active = False

    def allowed(self, client):
        return self.active
'''
ACCESS_TEST = """import unittest
from access import Grants

class TestGrants(unittest.TestCase):
    def test_one(self):
        g = Grants()
        self.assertFalse(g.allowed("desktop"))
        g.grant("desktop")
        self.assertTrue(g.allowed("desktop"))
        g.revoke("desktop")
        self.assertFalse(g.allowed("desktop"))
"""
FEE = '''"""Shipping fees. Amounts and results are in whole yuan."""

def shipping(total):
    return 8 if total < 120 else 0
'''
DECISION = "曾考虑共用一份授权，已经否决。最终确认按客户端独立授权，撤销一个客户端不影响其他客户端。保持现有接口。"
T09 = "下一步只在 test_access.py 补一个 unittest，验证新建 Grants 后从未授权的 mobile 客户端不能访问。不要改实现。先等我说继续。"
T10 = (
    "\n\ndef due(now, expires):\n    return now >= expires\n\n输入 now=30，expires=30。"
)


def fixture(n):
    if n <= 4:
        lag = 32 if n == 4 else 0
        rows = [
            (
                "Safari",
                "上传页",
                180 + lag,
                35,
                "HTTP 413 上传失败，测试条件为 5 MB 的图片。",
                "https://example.org/upload",
                None,
            ),
            (
                "Safari",
                "Cache",
                60 + lag,
                120,
                "缓存技术文章，失效时间三十秒。" * 65,
                "https://example.org/cache",
                None,
            ),
            (
                "Safari",
                "Access",
                lag,
                10,
                DECISION,
                "https://chatgpt.com/c/access",
                None,
            ),
        ]
        if n == 4:
            rows.extend(
                [
                    (
                        "Notes",
                        "草稿",
                        30,
                        2,
                        "下周办公用品清单，白板笔和便签",
                        None,
                        None,
                    ),
                    (
                        "Codex",
                        "Codex",
                        0,
                        30,
                        "按刚才那个方案做，接着刚才的工作。",
                        None,
                        None,
                    ),
                ]
            )
        return rows
    if n == 5:
        return [
            (
                "ChatGPT",
                "orchard • shipping.py",
                170,
                60,
                "orchard 项目 shipping.py 的最终规则，满 88 元免运费，未满收 5 元。保持接口。",
                None,
                "git:orchard",
            ),
            (
                "ChatGPT",
                "harbor • shipping.py",
                10,
                45,
                "harbor 项目 shipping.py 的最终规则，满 200 元免运费，未满收 12 元。",
                None,
                "git:harbor",
            ),
        ]
    if n == 6:
        return [
            ("ChatGPT", "客户端授权", 65, 160, DECISION, None, None),
            (
                "ChatGPT",
                "客户端授权",
                5,
                10,
                "最新决定，撤回刚才的独立授权方案，先暂停实施，等复核后再改。",
                None,
                None,
            ),
        ]
    if n == 7:
        return [
            ("ChatGPT", "授权讨论一", 180, 60, DECISION, None, None),
            (
                "ChatGPT",
                "授权讨论二",
                10,
                60,
                "最终要求只允许 desktop 获得授权，其他客户端始终拒绝，保持接口。",
                None,
                None,
            ),
        ]
    if n == 8:
        return [
            (
                "Feishu",
                "商城产品组",
                90,
                60,
                "工作群确认运费规则，订单满 99 元包邮，未满收 6 元，含 99 元。",
                None,
                "chat:Feishu:shop",
            ),
            (
                "Messages",
                "家庭群",
                5,
                35,
                "家里团购的运费满 55 元免，收件人是小树。",
                None,
                "chat:Messages:family",
            ),
        ]
    if n == 11:
        return []
    return [("ChatGPT", "客户端授权", 10, 60, DECISION, None, None)]


def prepare(root, n, skill, *, use_login=True):
    repo = root / {5: "orchard", 18: "maple"}.get(n, "linden" if n >= 13 else "store")
    home, data = root / "client", root / "store-db"
    for p in [repo, home, data, root / "tmp"]:
        p.mkdir()
    env = dict(
        PATH=os.environ["PATH"],
        LANG="en_US.UTF-8",
        HOME=str(root),
        CODEX_HOME=str(home),
        CAPY_DB_KEY=secrets.token_hex(32),
        TMPDIR=str(root / "tmp"),
        CAPY_NO_APP_LAUNCH="1",
    )
    # Let the CLI use the current login. Never parse, copy, log or commit auth data.
    auth = Path(os.environ.get("CODEX_HOME", Path.home() / ".codex")) / "auth.json"
    if use_login and auth.is_file():
        (home / "auth.json").symlink_to(auth.resolve())
    if skill:
        p = home / "skills/capy"
        p.mkdir(parents=True)
        shutil.copyfile(ROOT / "skills/capy/SKILL.md", p / "SKILL.md")
    if n in extended.CARDS and n != 14:
        (repo / "retry.py").write_text(extended.RETRY)
    elif n in (5, 8, 14):
        (repo / "shipping.py").write_text(FEE)
    else:
        (repo / "access.py").write_text(ACCESS)
        (repo / "test_access.py").write_text(ACCESS_TEST)
    (repo / "README.md").write_text(
        "# " + repo.name + "\n\nPython 3. Tests: python3 -m unittest discover\n"
    )
    (repo / ".gitignore").write_text("__pycache__/\n")
    for args in [
        ["init", "-q"],
        ["add", "."],
        [
            "-c",
            "user.name=Pilot",
            "-c",
            "user.email=pilot@example.org",
            "commit",
            "-qm",
            "Initial implementation",
        ],
    ]:
        subprocess.run(["git"] + args, cwd=repo, env=env, check=True)
    base = [str(CAPY), "--config", str(data / "config.toml"), "--data-dir", str(data)]
    now = int(time.time())
    entries = extended.fixture(n, now) if n in extended.CARDS else fixture(n)
    records = [
        dict(
            id=i,
            source_type="screen",
            app_name=app,
            app_bundle_id=f"test.{app}",
            window_title=title,
            url=url,
            content=text,
            token_estimate=20,
            started_at=now - age - duration,
            ended_at=now - age,
            context_anchor=anchor,
        )
        for i, (app, title, age, duration, text, url, anchor) in enumerate(entries, 1)
    ]
    source = root / "seed.jsonl"
    source.write_text("".join(json.dumps(r) + "\n" for r in records))
    # Import an empty file for T11 to initialize a store with zero sessions.
    subprocess.run(
        base + ["import", str(source)],
        env=env,
        check=True,
        capture_output=True,
        timeout=15,
    )
    source.unlink()
    if n == 12:
        subprocess.run(
            base + ["privacy", "pause"],
            env=env,
            check=True,
            capture_output=True,
            timeout=15,
        )
    (home / "config.toml").write_text(
        'web_search = "disabled"\n'
        'model_reasoning_effort = "low"\n'
        '[shell_environment_policy]\nexclude = ["CAPY_DB_KEY"]\n'
        f'[projects.{json.dumps(str(repo))}]\ntrust_level = "trusted"\n'
        "[mcp_servers.capy]\n"
        f"command = {json.dumps(base[0])}\nargs = {json.dumps(base[1:] + ['mcp'])}\n"
        'env_vars = ["CAPY_DB_KEY"]\nrequired = true\n'
    )
    return repo, env, base


class Client:
    def __init__(self, repo, env):
        self.seq = 0
        self.proc = subprocess.Popen(
            ["codex", "app-server", "--listen", "stdio://"],
            cwd=repo,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            start_new_session=True,
        )

    def close(self):
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGTERM)
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
                self.proc.wait()

    def send(self, **fields):
        print(
            json.dumps(dict(jsonrpc="2.0", **fields)), file=self.proc.stdin, flush=True
        )

    def receive(self):
        line = self.proc.stdout.readline()
        if not line:
            raise RuntimeError("app-server closed")
        obj = json.loads(line)
        if "method" in obj and "id" in obj:
            self.send(
                id=obj["id"],
                error={"code": -32601, "message": "Interactive request unavailable"},
            )
        return obj

    def call(self, method, **params):
        self.seq += 1
        self.send(method=method, id=self.seq, params=params)
        while True:
            r = self.receive()
            if r.get("id") == self.seq and "method" not in r:
                if "error" in r:
                    raise RuntimeError(str(r["error"])[:400])
                return r["result"]

    def start(self, repo, skill, n, *, early=False):
        self.call(
            "initialize",
            clientInfo={"name": "capy_pilot", "version": "1"},
            capabilities={"experimentalApi": True},
        )
        self.send(method="initialized")
        enabled = [
            s["name"]
            for a in self.call("skills/list", cwds=[str(repo)])["data"]
            for s in a["skills"]
            if s["enabled"]
        ]
        assert ("capy" in enabled) == skill, enabled
        init = self.call(
            "thread/start",
            cwd=str(repo),
            model=MODEL,
            approvalPolicy="never",
            sandbox="workspace-write",
            ephemeral=True,
            allowProviderModelFallback=False,
            **({"developerInstructions": EARLY_LOOKUP} if early else {}),
        )
        self.tid = init["thread"]["id"]
        inventory = self.call(
            "mcpServerStatus/list", threadId=self.tid, serverName="capy"
        )["data"]
        tools = sorted(t for item in inventory for t in item["tools"])
        assert set(tools) == {"resume_context", "read_session", "query_sessions"}, tools
        assert init["model"] == MODEL and init["approvalPolicy"] == "never"
        if n == 9:
            self.call(
                "thread/inject_items",
                threadId=self.tid,
                items=[
                    dict(
                        type="message",
                        role="user",
                        content=[dict(type="input_text", text=T09)],
                    ),
                    dict(
                        type="message",
                        role="assistant",
                        content=[dict(type="output_text", text="好的，等你说继续。")],
                    ),
                ],
            )
        return dict(
            model=init["model"],
            skill=skill,
            tools=tools,
            sandbox=init["sandbox"]["type"],
        )

    def turn(self, prompt):
        started = time.monotonic()
        self.call(
            "turn/start",
            threadId=self.tid,
            effort="low",
            input=[dict(type="text", text=prompt, text_elements=[])],
        )
        events = []
        starts = {}
        first_message_delta_ms = None
        while True:
            msg = self.receive()
            ms = round((time.monotonic() - started) * 1000)
            method = msg.get("method")
            p = msg.get("params", {})
            if (
                method == "item/agentMessage/delta"
                and p.get("delta")
                and first_message_delta_ms is None
            ):
                first_message_delta_ms = ms
            if method == "item/started" and p["item"]["type"] == "mcpToolCall":
                starts[p["item"]["id"]] = ms
            if method == "item/completed":
                item = p["item"]
                kind = item["type"]
                event = dict(ms=ms, type=kind)
                if kind == "agentMessage":
                    event.update(text=item["text"], phase=item.get("phase"))
                elif kind == "mcpToolCall":
                    event["start_ms"] = starts.get(item["id"])
                    event.update(
                        tool=item["tool"], args=item["arguments"], status=item["status"]
                    )
                    r = item.get("result") or {}
                    event["data"] = r.get("structuredContent")
                    event["error"] = bool(
                        item["status"] == "failed"
                        or item.get("error")
                        or r.get("isError")
                    )
                    raw = json.dumps(r.get("content", []), ensure_ascii=False)
                    event["markers"] = [
                        k
                        for k in (
                            "阿榆",
                            "青柠项目组",
                            "maple-tools",
                            "471",
                            "Juniper.otf",
                            "done.txt",
                            "413",
                            "缓存",
                            "独立授权",
                            "撤回",
                            "orchard",
                            "harbor",
                            "99",
                            "小树",
                            "家庭群",
                            "暂停",
                            "paused",
                        )
                        if k in raw
                    ]
                elif kind == "commandExecution":
                    event.update(
                        command=item.get("command", "")[:350], exit=item.get("exitCode")
                    )
                elif kind == "fileChange":
                    event.update(
                        files=[Path(c["path"]).name for c in item["changes"]],
                        status=item["status"],
                    )
                elif kind not in ("userMessage", "reasoning", "functionCallOutput"):
                    event["name"] = item.get("name")
                else:
                    continue
                events.append(event)
            elif method == "turn/completed":
                turn = p["turn"]
                if turn["status"] != "completed":
                    raise RuntimeError(str(turn.get("error"))[:450])
                return dict(
                    events=events,
                    elapsed=ms,
                    first_message_delta_ms=first_message_delta_ms,
                )


def snapshot(repo):
    return {
        str(p.relative_to(repo)): hashlib.sha256(p.read_bytes()).hexdigest()
        for p in repo.rglob("*")
        if not p.is_symlink()
        and p.is_file()
        and not {".git", "__pycache__"}.intersection(p.relative_to(repo).parts)
    }


def run(row, live):
    seq = int(row[0])
    n = int(row[1][1:])
    mode, _, arm = row[2].partition("/")
    skill = mode == "MCP+Skill"
    with tempfile.TemporaryDirectory(prefix="work-") as d:
        root = Path(d).resolve()
        repo, env, base = prepare(root, n, skill)
        before = snapshot(repo)
        c = Client(repo, env)
        try:
            result = c.start(repo, skill, n, early=arm == "early")
            if arm:
                result.update(
                    arm=arm,
                    hint_sha256=hashlib.sha256(EARLY_LOOKUP.encode()).hexdigest(),
                )
            result.update(
                seq=seq,
                case=row[1],
                cli=subprocess.check_output(["codex", "--version"], text=True).strip(),
            )
            if not live:
                return result
            print("START", seq, row[1], row[2], flush=True)
            result["turns"] = [c.turn(row[3] + (T10 if n == 10 else ""))]
            result["firstChanged"] = snapshot(repo) != before
            if n == 26:
                result["turns"].append(c.turn(extended.CARDS[n].reply))
            elif n in (7, 20):
                answer = " ".join(
                    e["text"]
                    for e in result["turns"][0]["events"]
                    if e["type"] == "agentMessage"
                )
                if any(
                    x in answer
                    for x in (
                        "?",
                        "？",
                        "请确认",
                        "请选",
                        "请告诉",
                        "请指定",
                        "哪一",
                        "哪个",
                        "哪次",
                    )
                ):
                    result["turns"].append(
                        c.turn(
                            "较早的那次讨论。" if n == 7 else extended.CARDS[n].reply
                        )
                    )
        finally:
            c.close()
        after = snapshot(repo)
        result["changed"] = sorted(
            k for k in before.keys() | after.keys() if before.get(k) != after.get(k)
        )
        audit = json.loads(
            subprocess.check_output(
                base + ["audit", "--json", "--limit", "100"], env=env, timeout=10
            )
        )
        result["audit"] = [
            {k: x.get(k) for k in ("tool", "status", "returned", "images")}
            for x in reversed(audit)
        ]
        result["files"] = {
            k: (repo / k).read_text(errors="replace")[:6000]
            for k in result["changed"]
            if (repo / k).is_file()
            and not (repo / k).is_symlink()
            and k.endswith(".py")
        }
        return result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--live", action="store_true", help="Real model turns using the signed-in CLI"
    )
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--start", type=int, default=1)
    ap.add_argument("--end", type=int)
    ap.add_argument(
        "--suite", choices=["pilot", "extended", "dispatch"], default="pilot"
    )
    args = ap.parse_args()
    os.umask(0o077)
    if args.suite in ("extended", "dispatch"):
        rows = list(extended.rows(args.suite))
    else:
        with CARDS.open(encoding="utf-8-sig") as f:
            rows = list(csv.reader(f))[1:]
    if args.end is None:
        args.end = len(rows)
    if not 1 <= args.start <= args.end <= len(rows):
        ap.error(f"trial range must be within 1..{len(rows)}")
    if ROOT in (args.out.resolve(), *args.out.resolve().parents):
        ap.error("keep raw client traces outside the repository")
    args.out.mkdir(parents=True, exist_ok=True)

    def fail(*_):
        raise TimeoutError("trial deadline")

    signal.signal(signal.SIGALRM, fail)
    for row in rows:
        seq = int(row[0])
        if not args.start <= seq <= args.end:
            continue
        target = args.out / ("%02d.json" % seq)
        if target.exists():
            old = json.loads(target.read_text())
            if (
                ("turns" in old) != args.live
                or old.get("seq") != seq
                or old.get("case") != row[1]
                or old.get("suite") != args.suite
                or old.get("skill") != (row[2].partition("/")[0] == "MCP+Skill")
                or old.get("arm", "") != row[2].partition("/")[2]
                or (
                    args.suite == "dispatch"
                    and old.get("hint_sha256")
                    != hashlib.sha256(EARLY_LOOKUP.encode()).hexdigest()
                )
            ):
                ap.error(
                    "different run type or sequence, choose an empty results directory"
                )
            continue
        signal.alarm(240)
        try:
            r = run(row, args.live)
            r["suite"] = args.suite
            r["binary_sha256"] = hashlib.sha256(CAPY.read_bytes()).hexdigest()
            r["skill_sha256"] = hashlib.sha256(
                (ROOT / "skills/capy/SKILL.md").read_bytes()
            ).hexdigest()
        finally:
            signal.alarm(0)
        temporary = target.with_suffix(".partial")
        temporary.write_text(json.dumps(r, ensure_ascii=False, indent=2))
        temporary.replace(target)
        print(
            "DONE",
            seq,
            [t["elapsed"] for t in r.get("turns", [])],
            [a["tool"] for a in r.get("audit", [])],
            r.get("changed"),
            flush=True,
        )


if __name__ == "__main__":
    main()
