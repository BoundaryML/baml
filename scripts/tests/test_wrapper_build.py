import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest

REPO = Path(__file__).resolve().parents[2]
BUILD = REPO / "baml_language/wrapper/build"

# Stands in for `baml-cli pack`: writes the file named by --output, as the real
# command does, and fails the same way when that file's directory is missing.
FAKE_CLI = textwrap.dedent(
    f"""\
    #!{sys.executable}
    import sys
    from pathlib import Path

    Path(sys.argv[sys.argv.index("--output") + 1]).write_bytes(b"packed")
    """
)


@unittest.skipIf(os.name == "nt", "the stand-in compiler is a POSIX script")
class WrapperBuildTests(unittest.TestCase):
    def test_creates_missing_output_directories(self):
        # Package managers pass an install prefix whose bin/ does not exist yet.
        with tempfile.TemporaryDirectory() as temporary:
            cli = Path(temporary) / "baml-cli"
            cli.write_text(FAKE_CLI)
            cli.chmod(cli.stat().st_mode | stat.S_IXUSR)
            output = Path(temporary) / "prefix" / "bin" / "baml"

            result = subprocess.run(
                [sys.executable, str(BUILD), "--cli", str(cli), "--output", str(output), "--no-self-update"],
                capture_output=True,
                text=True,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(output.read_bytes(), b"packed")


if __name__ == "__main__":
    unittest.main()
