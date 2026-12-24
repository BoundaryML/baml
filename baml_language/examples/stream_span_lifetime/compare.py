#!/usr/bin/env python3
"""Run identical offline streaming code on installed nightly and local BAML."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
SQL = """SELECT span_name, span_reason, status, input_args['input'] AS input,
    output_value['value'] AS output, error_value
    FROM spans WHERE span_type = 'function' AND span_name LIKE '%Extract%'
    ORDER BY start_time"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--nightly", default="0.22.3-nightly.20261013.b")
    parser.add_argument("--local-cli", type=Path, default=HERE.parents[1] / "target/debug/baml-cli")
    parser.add_argument("--telemetry", choices=["medium", "high"], default="medium")
    args = parser.parse_args()
    local = str(args.local_cli.resolve())
    output = Path(tempfile.mkdtemp(prefix="baml-stream-spans-"))
    env = dict(os.environ, CI="true", BOUNDARY_API_KEY="local", BAML_TELEMETRY=args.telemetry)
    for name, command in [("nightly", ["baml"]), ("local", [local])]:
        project = output / name
        (project / "baml_src").mkdir(parents=True)
        for file in ["baml.toml", "baml_src/main.baml"]:
            shutil.copyfile(HERE / file, project / file)
        # The pinned nightly predates the CI=true skill-check silence.
        run_env = (
            dict(env, BAML_TOOLCHAIN=args.nightly, DEV_BAML_CLI_DISABLE_AGENT_DETECTION="1")
            if name == "nightly"
            else env
        )
        # Run from the project directory: the pinned nightly predates `--project-dir`.
        subprocess.run(command + ["run", "main"],
            cwd=project, env=run_env, check=True)
        # Read both formats with the updated local reader.
        result = subprocess.run([local, "local", "recordings", "query", "--project-dir", str(project),
            "--output-format", "json", SQL],
            env=env, check=True, capture_output=True, text=True)
        (output / f"{name}.json").write_text(result.stdout)
        evidence = json.loads(result.stdout)
        if evidence["outcome"]["unsealed"] or evidence["outcome"]["diagnostics"]:
            raise RuntimeError(f"{name}: recording did not seal cleanly: {evidence['outcome']}")
        print(f"\n{name}:")
        print(json.dumps(evidence["rows"], indent=2))
    print(f"\nRecordings and query results: {output}")


if __name__ == "__main__":
    main()
