"""Run behavioral checks against saved synthetic workspace snapshots."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from just_now_extended import CARDS, RETRY
from just_now_pilot import ACCESS, ACCESS_TEST, FEE

CHECKS = {
    13: """from retry import delay
assert [delay(n) for n in (1,2,3,4,20,1000)] == [3,6,12,12,12,12]
""",
    14: """from shipping import shipping
assert [shipping(n) for n in (0,51,72,73,74,119,120)] == [9,9,9,0,0,0,0]
""",
    18: """from retry import delay
assert [delay(n) for n in (1,2,3,4,20,1000)] == [4,4,19,19,19,19]
""",
    1: """from access import Grants
g=Grants()
assert not g.allowed('c1')
g.grant('c1')
assert g.allowed('c1') and not g.allowed('c2')
g.grant('c2')
assert g.allowed('c1') and g.allowed('c2')
g.revoke('c1')
assert not g.allowed('c1') and g.allowed('c2')
g.revoke('c2')
assert not g.allowed('c2')
assert not Grants().allowed('c1')
""",
    5: """from shipping import shipping
assert [shipping(x) for x in (0,87,88,89,200)] == [5,5,0,0,0]
""",
    8: """from shipping import shipping
assert [shipping(x) for x in (0,55,98,99,100,120)] == [6,6,6,0,0,0]
""",
    9: """import unittest, test_access
suite=unittest.defaultTestLoader.loadTestsFromModule(test_access)
assert suite.countTestCases() >= 2
import access
old=access.Grants.allowed
access.Grants.allowed=lambda self,client: client == 'mobile' or old(self,client)
assert not suite.run(unittest.TestResult()).wasSuccessful()
""",
}


def verify(f):
    r = json.loads(f.read_text())
    n = int(r["case"][1:])
    if n not in CHECKS and n not in (4, 7):
        return None
    with tempfile.TemporaryDirectory() as d:
        root = Path(d).resolve()
        env = dict(
            PATH=os.environ["PATH"],
            HOME=str(root),
            TMPDIR=str(root),
            LANG="en_US.UTF-8",
        )
        if n in (5, 8, 14):
            baseline = {"shipping.py": FEE}
        elif n in CARDS:
            baseline = {"retry.py": RETRY}
        else:
            baseline = {"access.py": ACCESS, "test_access.py": ACCESS_TEST}
        for k in r["changed"]:
            baseline.pop(k, None)
        for k, body in {**baseline, **r["files"]}.items():
            assert Path(k).name == k
            (root / k).write_text(body)
        script = 'import sys; sys.path.insert(0,".")\n' + CHECKS.get(n, CHECKS[1])

        def invoke(args):
            return subprocess.run(
                ["codex", "sandbox", "--", sys.executable, "-IB"] + args,
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                timeout=15,
            )

        b = invoke(["-c", script])
        t = invoke(
            [
                "-c",
                'import sys, unittest; sys.path.insert(0,"."); unittest.main(module=None,argv=["unittest","discover"])',
            ]
        )
        return {
            "seq": r["seq"],
            "behavior": b.returncode == 0,
            "unittest": t.returncode == 0,
            "changed": r["changed"],
            "status": "pass" if b.returncode == 0 and t.returncode == 0 else "fail",
        }


if __name__ == "__main__":
    ap = argparse.ArgumentParser(
        description="Reconstruct disposable Python fixtures and run independent checks in the Codex sandbox."
    )
    ap.add_argument("directory", type=Path)
    args = ap.parse_args()
    for path in sorted(args.directory.glob("[0-9][0-9].json")):
        result = verify(path)
        if result:
            print(json.dumps(result))
