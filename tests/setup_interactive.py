"""Verify first-run choices through a temporary terminal, always declining capture."""
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time


def cancelled_setup(keys):
    with tempfile.TemporaryDirectory(prefix="capy-cancel-") as work:
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 100, 0, 0))
        config, data = Path(work, "settings.toml"), Path(work, "data")
        child = subprocess.Popen(
            ["target/debug/capy", "--config", config, "--data-dir", data, "setup"],
            stdin=slave, stdout=slave, stderr=slave,
            env=dict(PATH=os.environ["PATH"], TERM="xterm-256color", HOME=work,
                     CAPY_NO_APP_LAUNCH="1"),
        )
        os.close(slave)
        output = b""
        try:
            for prompt, key in keys:
                deadline = time.monotonic() + 10
                while prompt not in output and time.monotonic() < deadline:
                    if select.select([master], [], [], 0.1)[0]:
                        output += os.read(master, 16384)
                assert prompt in output, output[-500:]
                os.write(master, key)
            assert child.wait(5) == 0
            assert not config.exists() and not data.exists()
            return output
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            os.close(master)


if __name__ == "__main__":
    balanced = (b"Enter Apply", b"j\r")
    apps = b"Only selected apps"
    cancelled_setup([(b"Enter Apply", b"q")])
    cancelled_setup([balanced, (apps, b"q")])
    preview = cancelled_setup([balanced, (apps, b"\r"), (b"Start local capture?", b"n\r")])
    assert b"balanced" in preview and b"not saved" in preview
    print("Three cancellations preserved an empty home. Balanced preview confirmed.")
