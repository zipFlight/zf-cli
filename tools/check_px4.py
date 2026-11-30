#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Compare ZipFlight's PX4 reader with pyulog on real logs.

For every topic it checks the row count, the rows per instance and the sum of every numeric
field. Parameters are compared by final value.

Usage: check_px4.py path/to/zf LOG.ulg [LOG.ulg ...]
Requires: pip install pyulog
"""
import json
import math
import subprocess
import sys

import numpy as np
from pyulog import ULog


def close(a, b):
    return math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-6)


def leaf(name):
    return name.rsplit(".", 1)[-1]


def check(zf, path):
    ours = json.loads(subprocess.run([zf, "inspect", "--json", path], check=True,
                                     capture_output=True, text=True).stdout)
    ulog = ULog(path)
    ref = {}
    for d in ulog.data_list:
        t = ref.setdefault(d.name, {"rows": 0, "instances": {}, "sums": {}})
        n = len(d.data["timestamp"])
        if n == 0:
            continue
        t["rows"] += n
        t["instances"][str(d.multi_id)] = n
        for f in d.field_data:
            name = f.field_name
            if name == "timestamp" or leaf(name).startswith("_padding") or f.type_str == "char":
                continue
            values = d.data[name].astype(np.float64)
            t["sums"][name] = t["sums"].get(name, 0.0) + float(values[np.isfinite(values)].sum())
    ref = {k: v for k, v in ref.items() if v["rows"]}

    problems = []
    for name in sorted(set(ref) | set(ours["types"])):
        r, o = ref.get(name), ours["types"].get(name)
        if r is None or o is None:
            problems.append(f"{name}: only in {'zf' if r is None else 'pyulog'}")
            continue
        if r["rows"] != o["rows"]:
            problems.append(f"{name}: rows {o['rows']} vs pyulog {r['rows']}")
            continue
        if r["instances"] != {k: v for k, v in o["instances"].items()}:
            problems.append(f"{name}: instances {o['instances']} vs {r['instances']}")
        sums = {f["name"]: f["sum"] for f in o["fields"]}
        for field, total in r["sums"].items():
            if field not in sums:
                problems.append(f"{name}.{field}: missing in zf")
            elif not close(sums[field], total):
                problems.append(f"{name}.{field}: sum {sums[field]!r} vs {total!r}")
    ref_params = dict(ulog.initial_parameters)
    for _, name, value in ulog.changed_parameters:
        ref_params[name] = value
    for name in sorted(set(ref_params) | set(ours["params"])):
        a, b = ours["params"].get(name), ref_params.get(name)
        if a is None or b is None or not close(a, b):
            problems.append(f"param {name}: {a} vs {b}")

    rows = sum(t["rows"] for t in ref.values())
    fields = sum(len(t["sums"]) for t in ref.values())
    s = ours["summary"]
    print(f"{path}\n  {rows} messages, {len(ref)} topics, {fields} numeric fields, "
          f"{len(ref_params)} parameters")
    print(f"  time range {s['first_t_us']}..{s['last_t_us']}, "
          f"pyulog {ulog.start_timestamp}..{ulog.last_timestamp}")
    if problems:
        print(f"  {len(problems)} DIFFERENCES")
        for p in problems[:25]:
            print("   ", p)
    else:
        print("  identical")
    return not problems


if __name__ == "__main__":
    ok = all([check(sys.argv[1], p) for p in sys.argv[2:]])
    sys.exit(0 if ok else 1)
