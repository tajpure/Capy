"""Exercise a real Codex MCP connection using synthetic records and no model turn.

Run after cargo build --locked --bins. This script uses a disposable HOME and
CODEX_HOME. It never connects to an existing Capy server or screen capture.
"""
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time


def run(root, capy, short=False):
    now = int(time.time())
    env = {k: os.environ[k] for k in ("PATH", "LANG", "TMPDIR") if k in os.environ}
    env.update(HOME=str(root), CODEX_HOME=str(root / "codex"), CAPY_DB_KEY=secrets.token_hex(32))
    config = root / "capy.toml"
    base = [str(capy), "--config", str(config), "--data-dir", str(root)]
    records = []

    def add(age, app, title, text, url=None, duration=60):
        records.append(dict(id=len(records) + 1, source_type="screen", app_name=app,
                            app_bundle_id=f"test.{app}", window_title=title, url=url,
                            started_at=now-age, ended_at=now-age+duration, content=text, token_estimate=20))

    if short:
        # A long discussion, dense article, ten-second decision and 30s in the host.
        add(510, "Safari", "Alpha", "ALPHA" + "数据库设计" * 299, "https://chatgpt.com/c/alpha", 300)
        add(210, "Safari", "Beta", "BRAVO缓存技术文章".ljust(1000, "字"), "https://example.org/cache", 120)
        add(80, "Messages", "私人聊天", "PRIVATE family dinner tonight", duration=30)
        add(40, "Safari", "Access", "FINAL separate grants per client.".rjust(84, "字"),
            "https://chatgpt.com/c/access", 10)
        add(30, "Codex", "Codex", "ECHO implement the last proposal", duration=30)
    else:
        add(1500, "Safari", "Alpha", "ALPHA database sharding", "https://chatgpt.com/c/alpha")
        add(1020, "Feishu", "Beta", "BRAVO add an export action to orders")
        add(740, "Messages", "私人聊天", "PRIVATE family dinner tonight")
        add(600, "Safari", "Access", "Draft shared credentials. FINAL separate grants per client.",
            "https://chatgpt.com/c/access")
        add(70, "Codex", "Codex", "ECHO implement the last proposal")
    data = root / "sessions.jsonl"
    data.write_text("".join(json.dumps(r)+"\n" for r in records))
    subprocess.run(base+["import", str(data)], env=env, check=True, capture_output=True, timeout=20)

    home = root / "codex"
    home.mkdir()
    (home / "config.toml").write_text(
        f'[mcp_servers.capy]\ncommand = {json.dumps(base[0])}\n'
        f'args = {json.dumps(base[1:] + ["mcp"])}\n'
        'env_vars = ["CAPY_DB_KEY"]\n'
    )
    server = subprocess.Popen(["codex", "app-server", "--stdio"], cwd=root, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    try:
        seq = 0

        def call(method, params):
            nonlocal seq
            seq += 1
            req = dict(jsonrpc="2.0", method=method, params=params, id=seq)
            print(json.dumps(req), file=server.stdin, flush=True)
            for line in server.stdout:
                msg = json.loads(line)
                if msg.get("id") == seq:
                    assert "result" in msg, msg.get("error")
                    return msg["result"]
            raise RuntimeError("Codex closed the connection")

        call("initialize", {"clientInfo": {"name": "capy_fixture", "version": "1"},
                            "capabilities": {"experimentalApi": True}})
        print('{"jsonrpc":"2.0","method":"initialized"}', file=server.stdin, flush=True)
        thread = call("thread/start", dict(cwd=str(root), ephemeral=True, sandbox="read-only",
                                           approvalPolicy="never"))["thread"]["id"]
        for args in [{}, {"time_range": "15m"}, {"app": "ChatGPT", "time_range": "15m"}]:
            start = time.monotonic()
            result = call("mcpServer/tool/call", dict(server="capy", tool="resume_context",
                                                      threadId=thread, arguments=args))
            wire = json.dumps(result, ensure_ascii=False)
            assert result["structuredContent"]["history_access"] == "allowed"
            assert result["structuredContent"]["capture_status"] == "paused"
            assert result["structuredContent"]["recommended_session"] == 4
            assert not result["structuredContent"]["requires_confirmation"]
            assert "FINAL separate grants" in wire, wire[:1000]
            for excluded in ["ALPHA", "BRAVO", "PRIVATE", "ECHO", "私人聊天", "Feishu", "Messages"]:
                assert excluded not in wire, excluded
            print(f"Codex → Capy {args} OK, {(time.monotonic()-start)*1000:.1f} ms")
        audit = json.loads(subprocess.check_output(base+["audit", "--json"], env=env, timeout=10))
        assert len(audit) == 3
        for e in audit:
            assert e["status"] == "resolved" and e["images"] == 0
            assert e["returned"] == [{"app": "Safari", "kind": "primary", "session_id": 4}], e
        print("Audit matched the three responses")
        print(subprocess.check_output(base+["audit", "--details", "--limit", "1"],
                                      env=env, text=True, timeout=10))

        # A second independent conversation. The same client must now ask
        # before reading, and a precise follow-up must retrieve only Access.
        add(50 if short else 230, "Safari", "Encryption", "DELTA rotate all encryption keys every month.",
            "https://chatgpt.com/c/encryption", 10 if short else 60)
        data.write_text(json.dumps(records[-1])+"\n")
        subprocess.run(base+["import", str(data)], env=env, check=True,
                       capture_output=True, timeout=20)

        def resume(**args):
            return call("mcpServer/tool/call", dict(server="capy", tool="resume_context",
                                                     threadId=thread, arguments=args))

        for args in [{}, {"app": "ChatGPT", "time_range": "15m"}]:
            result = resume(**args)
            assert result["structuredContent"]["status"] == "ambiguous", result
            assert result["structuredContent"]["requires_confirmation"]
            assert not any(tag in json.dumps(result) for tag in ["FINAL", "DELTA", "https://", "PRIVATE"])
        selected = resume(app="ChatGPT", topic="grants", time_range="15m")
        assert "FINAL separate grants" in json.dumps(selected) and "DELTA" not in json.dumps(selected)
        assert resume(app="Firefox")["structuredContent"]["status"] == "not_found"
        audit = json.loads(subprocess.check_output(base+["audit", "--json"], env=env, timeout=10))
        assert audit[0]["returned"] == [] and audit[0]["status"] == "not_found"
        for item in audit[2:4]:
            assert {r["session_id"] for r in item["returned"]} == {4, 6}
            assert all(r["kind"] == "candidate" for r in item["returned"])
        print("Two ambiguous queries withheld both texts. Explicit choice and no-match checks passed.")
        if short:
            for topic, expected in [("缓存", 2), ("数据库设计", 1)]:
                selected = resume(topic=topic, time_range="15m")
                assert selected["structuredContent"]["recommended_session"] == expected
                assert not any(tag in json.dumps(selected) for tag in ["FINAL", "DELTA", "PRIVATE", "ECHO"])
            print("Both explicit topics override the default ranking.")
            article = resume(target_kind="article", time_range="15m")
            assert article["structuredContent"]["recommended_session"] == 2
            assert "BRAVO" in json.dumps(article)
            assert not any(tag in json.dumps(article) for tag in ["FINAL", "DELTA", "PRIVATE", "ECHO"])
            missing = resume(target_kind="error", time_range="15m")
            assert missing["structuredContent"]["status"] == "not_found"
            print("Article matched. No unrelated fallback for a missing diagnostic.")
    finally:
        server.terminate()
        try:
            server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()


if __name__ == "__main__":
    import signal
    def timeout(*_):
        raise TimeoutError("Codex MCP smoke test timed out")
    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(60)
    for short in (False, True):
        with tempfile.TemporaryDirectory(prefix="capy-codex-") as work:
            run(Path(work), Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/capy").resolve(), short)
