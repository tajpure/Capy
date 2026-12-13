"""Pass real Vision output from the synthetic CaptureDiff fixtures through Capy's stdio MCP."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def check(capy, first, latest):
    with tempfile.TemporaryDirectory(prefix="capy-vision-") as root:
        env = dict(os.environ, CAPY_DB_KEY="ba" * 32, HOME=root)
        command = [capy, "--data-dir", root, "--config", f"{root}/config.toml"]
        records = []
        now = int(time.time())
        for app, body in [
            ("Claude", first),
            ("Terminal", latest),
            ("Messages", "shipping.js PRIVATE"),
            ("Codex", "Continue Claude's work"),
        ]:
            start = now - 100 + len(records) * 10
            records.append(dict(id=len(records) + 1, source_type="screen", app_bundle_id=f"test.{app}",
                                app_name=app, window_title=app, content=body, token_estimate=10,
                                started_at=start, ended_at=start + 4))
        data = Path(root, "records.jsonl")
        data.write_text("".join(json.dumps(record) + "\n" for record in records))
        subprocess.run(command + ["import", str(data)], env=env, check=True, timeout=15,
                       stdout=subprocess.DEVNULL)
        requests = [
            ("initialize", {"protocolVersion": "2025-11-25"}),
            ("tools/call", {"name": "resume_context", "arguments": {"source_app": "Claude"}}),
            ("tools/call", {"name": "resume_context", "arguments": {"source_app": "Cursor"}}),
        ]
        wire = "".join(json.dumps(dict(jsonrpc="2.0", id=i, method=m, params=p)) + "\n"
                       for i, (m, p) in enumerate(requests, 1))
        output = subprocess.run(command + ["mcp"], env=env, input=wire, stdout=subprocess.PIPE,
                                text=True, check=True, timeout=15)
        init, found, missing = [json.loads(s)["result"] for s in output.stdout.splitlines()]
        assert init["serverInfo"]["name"] == "capy"
        assert not found["isError"] and not missing["isError"]
        result = found["content"][0]["text"]
        assert first in result and latest in result and result.index(first) < result.index(latest), result
        assert "PRIVATE" not in result and "Codex" not in result
        assert "No saved match" in missing["content"][0]["text"]
        print(f"Vision → encrypted import → MCP: {first!r} → {latest!r} OK")


if __name__ == "__main__":
    capture, capy = sys.argv[1:]
    output = subprocess.check_output([capture], text=True, timeout=60)
    print(output, end="")
    prefix = "Vision on synthetic fixture: "
    lines = [s[len(prefix):] for s in output.splitlines() if s.startswith(prefix)]
    assert len(lines) == 4
    for i in (0, 2):
        check(capy, lines[i], lines[i + 1])
