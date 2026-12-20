"""Compare complete live listings on a generated 100k-file folder, without UI."""

import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from windows import ENGINE
from windows_folders import create


APP = Path(__file__).resolve().parents[2] / "gpui"
COUNT = 100_000
TEST = "benchmark::readers::windows_live_listing"


def test_executable():
    result = subprocess.run(
        ["cargo", "test", "--locked", "--release", "--no-run", "--message-format=json"],
        cwd=APP, check=True, stdout=subprocess.PIPE,
    )
    binaries = []
    for line in result.stdout.splitlines():
        obj = json.loads(line)
        if (obj.get("reason") == "compiler-artifact" and obj["target"]["name"] == "jffi"
                and obj["profile"]["test"] and obj.get("executable")):
            binaries.append(Path(obj["executable"]))
    if len(binaries) != 1:
        raise ValueError("Expected the release test executable from Cargo")
    return binaries[0]


def jffi(executable, folder):
    env = {k: v for k, v in os.environ.items() if not k.startswith("JFFI_")}
    env.update(JFFI_TEST_ENGINE=str(ENGINE), JFFI_BENCHMARK_LIST=str(folder))
    run = subprocess.run(
        [executable, "--exact", TEST, "--ignored", "--nocapture"],
        env=env, capture_output=True, check=True, timeout=120,
    )
    report, = [json.loads(line.removeprefix(b"Live listing ")) for line in run.stdout.splitlines()
               if line.startswith(b"Live listing ")]
    samples = report["samples_us"]
    if report["items"] != COUNT or len(samples) != 9 or not all(0 < v < math.inf for v in samples):
        raise ValueError("Incomplete JFFI listing")
    return samples


def arke(executable, folder):
    # Arke adds items to folders smaller than 100k. Only call it on our complete fixture.
    if sum(1 for _ in folder.iterdir()) != COUNT:
        raise ValueError("The generated folder must have exactly 100,000 files")
    with tempfile.TemporaryDirectory() as temp:
        output = Path(temp) / "report"
        subprocess.run(
            [executable, folder, "--bench", "list", "--bench-out", output],
            check=True, timeout=120, capture_output=True,
        )
        rows = output.read_text("utf-8").splitlines()
    fields = dict(line.split(": ", 1) for line in rows if ": " in line)
    elapsed = float(fields["service_total_ms"])
    if int(fields["items"]) != COUNT or not 0 < elapsed < math.inf:
        raise ValueError("Incomplete Arke listing")
    return elapsed


def compare(folder, test, rival, rounds):
    results = []
    for i in range(rounds):
        if i % 2:
            other = arke(rival, folder)
            ours = jffi(test, folder)
        else:
            ours = jffi(test, folder)
            other = arke(rival, folder)
        results.append({"first": "arke" if i % 2 else "jffi",
                        "jffi_us": ours, "arke_service_median_ms": other})
    return {"items": COUNT, "runs": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("arke", type=Path, help="Local Arke executable supporting --bench list")
    parser.add_argument("--rounds", default=12, type=int)
    args = parser.parse_args()
    if sys.platform != "win32" or not ENGINE.is_file():
        parser.error("Build JFFI on Windows with python jffi.py build first")
    if args.rounds < 2 or args.rounds % 2 or not args.arke.is_file():
        parser.error("Provide the Arke executable and a positive, even number of rounds")
    test = test_executable()
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp) / "Navigation"
        create(root, (("Reports", COUNT),))
        print(json.dumps(compare(root / "Reports", test, args.arke.resolve(), args.rounds), indent=2))


if __name__ == "__main__":
    main()
