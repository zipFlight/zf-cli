#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Compare ZipFlight's ArduPilot parser with pymavlink on real logs.

For every message type it checks the row count, the instance field, the units and the sum of
every numeric field. Parameters are compared by final value.

Usage: check_parser.py path/to/zf LOG.BIN [LOG.BIN ...]
Requires: pip install pymavlink
"""
import json
import math
import subprocess
import sys
import time

from pymavlink import DFReader


def reference(path):
    log = DFReader.DFReader_binary(path)
    types, params = {}, {}
    while True:
        m = log.recv_msg()
        if m is None:
            break
        fmt = m.fmt
        t = types.get(fmt.name)
        if t is None:
            t = types[fmt.name] = {"rows": 0, "sums": [0.0] * len(fmt.columns), "fmt": fmt}
        t["rows"] += 1
        sums = t["sums"]
        for i, col in enumerate(fmt.columns):
            v = getattr(m, col)
            if isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v):
                sums[i] += v
        if fmt.name == "PARM":
            params[m.Name] = m.Value
    return types, params


def close(a, b):
    return math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-6)


def check(zf, path):
    t0 = time.time()
    ours = json.loads(subprocess.run([zf, "inspect", "--json", path], check=True,
                                     capture_output=True, text=True).stdout)
    t1 = time.time()
    ref_types, ref_params = reference(path)
    t2 = time.time()
    problems = []
    for name in sorted(set(ref_types) | set(ours["types"])):
        r, o = ref_types.get(name), ours["types"].get(name)
        if r is None or o is None:
            problems.append(f"{name}: only in {'zf' if r is None else 'pymavlink'}")
            continue
        if r["rows"] != o["rows"]:
            problems.append(f"{name}: rows {o['rows']} vs pymavlink {r['rows']}")
            continue
        fmt = r["fmt"]
        if (fmt.instance_field or None) != o["instance_field"]:
            problems.append(f"{name}: instance field {o['instance_field']} vs {fmt.instance_field}")
        units = getattr(fmt, "units", None) or [""] * len(fmt.columns)
        for i, col in enumerate(fmt.columns):
            f = o["fields"][i]
            if f["name"] != col:
                problems.append(f"{name}: column {i} is {f['name']} vs {col}")
            if (f["unit"] or "") != units[i]:
                problems.append(f"{name}.{col}: unit {f['unit']!r} vs {units[i]!r}")
            if not close(f["sum"], r["sums"][i]):
                problems.append(f"{name}.{col}: sum {f['sum']!r} vs {r['sums'][i]!r}")
    for name in sorted(set(ref_params) | set(ours["params"])):
        a, b = ours["params"].get(name), ref_params.get(name)
        if a is None or b is None or not (close(a, b) or (math.isnan(a) and math.isnan(b))):
            problems.append(f"param {name}: {a} vs {b}")
    rows = sum(t["rows"] for t in ref_types.values())
    fields = sum(len(t["sums"]) for t in ref_types.values())
    print(f"{path}\n  {rows} messages, {len(ref_types)} types, {fields} fields, "
          f"{len(ref_params)} parameters; zf {t1 - t0:.2f} s, pymavlink {t2 - t1:.1f} s")
    print(f"  skipped bytes: {ours['summary']['skipped_bytes']}")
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
