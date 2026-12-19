"""Compare direct objc2 framework exports with one scan-macos-runtime index."""

import argparse
from collections import Counter
import csv
import gzip
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from objc2_runtime import compare, read_index


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("overlay", type=Path)
    parser.add_argument("index", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--observations", type=Path, help="live observe-objc2-runtime profile")
    args = parser.parse_args()
    header = "version build arch framework entry expected_path runtime_path path status unresolved".split()
    observations = None
    if args.observations:
        with gzip.open(args.observations) as stream:
            observations = json.load(stream)
        header.append("observed")
    rows = list(compare(read_index(args.index), args.overlay, observations))
    if not rows:
        raise SystemExit("no framework entries for this architecture")
    with args.report.open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(header)
        writer.writerows(rows)
    print(f"{len(rows)} entries: {dict(Counter((r[7], r[8]) for r in rows))}")
    if observations is not None:
        print(f"index vs observed: {dict(Counter((r[8], r[10]) for r in rows))}")


if __name__ == "__main__":
    main()
