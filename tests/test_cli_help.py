"""Run with python3 tests/test_cli_help.py /path/to/built/octoweb."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check_help(binary):
    with tempfile.TemporaryDirectory() as tmp:
        profile = Path(tmp) / "profile"
        env = {**os.environ, "OCTOWEB_CONFIG_DIR": str(profile)}
        env.pop("OCTOWEB_SSH_ASKPASS", None)
        for flag in ("--help", "-h"):
            result = subprocess.run([binary, flag], env=env, capture_output=True,
                                    text=True, check=True, timeout=5)
            assert "Usage: octoweb" in result.stdout
            assert not profile.exists(), "help initialized a browser profile"


if __name__ == "__main__":
    check_help(sys.argv[1])
