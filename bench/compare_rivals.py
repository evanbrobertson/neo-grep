#!/usr/bin/env python3
"""
Reproducible head-to-head benchmark harness comparing rg, neog, neog-pgo,
and (optionally) bgrep with piped stdout, interleaved
warm runs, parity checks, and exact Linux kernel wait4() Peak RSS measurements.

Usage:
    python3 bench/compare_rivals.py [--runs 7] [--bgrep /path/to/bgrep]
                                    [--repo /path/to/code-tree] [--out results.json]
"""

import argparse
import json
import math
import os
import re
import shutil
import statistics
import subprocess
import sys

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CORPUS_ROOT = os.path.join(REPO_ROOT, "target", "bench-corpus")
MEASURE_SRC = os.path.join(REPO_ROOT, "bench", "measure.c")
MEASURE_BIN = os.path.join(REPO_ROOT, "target", "bench-measure")
SYSCALL_COST_SRC = os.path.join(REPO_ROOT, "bench", "syscall_cost.c")
SYSCALL_COST_BIN = os.path.join(REPO_ROOT, "target", "bench-syscall-cost")

# A hook on `openat` (security agent, tracer, sandbox) makes it dearer than `openat2`, which
# such hooks rarely cover. Above this ratio the timings do not compare with a clean machine.
HOOK_RATIO = 1.2

ELAPSED_RE = re.compile(rb'"elapsed(?:_total)?":\{[^}]*\}')

STRESS_REGEXES = [
    ("err-code", [], r"ERR[0-9]{3}"),
    ("ticket", [], r"[A-Z]{2}-[0-9]{4}"),
    ("icase-warning", ["-i"], r"warning"),
    ("word-data", ["-w"], r"data"),
    ("alt-levels", [], r"error|warn|fatal"),
    ("inner-literal", [], r"fn [a-z_]+_handler"),
    ("ipv4", [], r"[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}"),
    ("hash8", [], r"\b[a-f0-9]{8}\b"),
    ("http-verb", [], r"(GET|POST|PUT) /api/v[0-9]/[a-z]+"),
    ("let-mut", [], r"let mut [a-z_]+"),
    ("ctor", [], r"[A-Za-z_][A-Za-z0-9_]*::new"),
    ("timestamp", [], r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}"),
    ("icase-alt", ["-i"], r"timeout|refused|reset"),
    ("user-id", [], r"user_id=[0-9]+"),
    ("word-error", ["-w"], r"error"),
    ("unsafe-block", [], r"unsafe\s*\{"),
    ("email", [], r"\w+@\w+\.com"),
    ("error-type", [], r"[A-Z][a-z]+Error"),
    ("hex-addr", [], r"0x[0-9a-fA-F]{8}"),
    ("todo-comment", [], r"^\s*//.*TODO"),
    ("long-token", [], r"[A-Za-z0-9]{40,}"),
    ("prefixed-ident", [], r"(foo|bar|baz)_[a-z]{3,6}"),
    ("icase-conn", ["-i"], r"connection (lost|closed)"),
    ("http-status", [], r"status=(4|5)[0-9]{2}"),
    ("impl-generic", [], r"\bimpl<[A-Z]>"),
]


def ensure_c_binary(src, bin_path):
    os.makedirs(os.path.dirname(bin_path), exist_ok=True)
    if not os.path.exists(bin_path) or os.path.getmtime(src) > os.path.getmtime(bin_path):
        cc = shutil.which("cc") or shutil.which("gcc") or shutil.which("clang")
        if not cc:
            sys.exit(f"error: C compiler (cc/gcc/clang) required to build {src}")
        subprocess.run([cc, "-O2", "-o", bin_path, src], check=True)


def ensure_measure_binary():
    ensure_c_binary(MEASURE_SRC, MEASURE_BIN)


def measure_syscall_cost():
    """Returns (openat_ns, openat2_ns): the cost of an open+close pair through each call."""
    ensure_c_binary(SYSCALL_COST_SRC, SYSCALL_COST_BIN)
    p = subprocess.run([SYSCALL_COST_BIN], stdout=subprocess.PIPE, text=True, check=True)
    openat_ns, openat2_ns = p.stdout.split()
    return int(openat_ns), int(openat2_ns)


def hook_detected(openat_ns, openat2_ns):
    return openat_ns > HOOK_RATIO * openat2_ns


def machine_info():
    """The syscall cost check, stored next to the results and printed with a warning if it fails."""
    openat_ns, openat2_ns = measure_syscall_cost()
    hooked = hook_detected(openat_ns, openat2_ns)
    print(f"syscall cost: openat+close {openat_ns} ns, openat2+close {openat2_ns} ns "
          f"(ratio {openat_ns / openat2_ns:.2f})", flush=True)
    if hooked:
        print("WARNING: syscall hook detected: results are not comparable with a clean machine "
              f"(openat costs more than {HOOK_RATIO}x openat2)", file=sys.stderr, flush=True)
    return {"openat_ns": openat_ns, "openat2_ns": openat2_ns, "hook_detected": hooked}


def ensure_corpora():
    needed = [
        os.path.join(CORPUS_ROOT, "tiny-tree"),
        os.path.join(CORPUS_ROOT, "dense-match", "dense.log"),
        os.path.join(CORPUS_ROOT, "huge-sparse", "sparse.txt"),
        os.path.join(CORPUS_ROOT, "regex-stress", "stress.txt"),
    ]
    if all(os.path.exists(p) for p in needed):
        return
    print("Generating deterministic benchmark corpora via cargo xtask bench...", flush=True)
    subprocess.run(
        ["cargo", "xtask", "bench", "--runs", "1", "--filter", "__none__"],
        cwd=REPO_ROOT,
        check=True,
    )


def strip_elapsed(data: bytes) -> bytes:
    return ELAPSED_RE.sub(b'"elapsed":{}', data)


def check_parity(rg_rc, rg_out, cand_rc, cand_out, parity_mode, is_json):
    if cand_rc != rg_rc:
        return f"RC({cand_rc}!={rg_rc})"
    a = strip_elapsed(cand_out) if is_json else cand_out
    b = strip_elapsed(rg_out) if is_json else rg_out
    if parity_mode == "exact":
        return "EXACT" if a == b else f"DIFF({len(a)}B vs {len(b)}B)"
    al = sorted(a.splitlines(keepends=True))
    bl = sorted(b.splitlines(keepends=True))
    if al == bl:
        return "SORTED"
    return f"DIFF({len(al)}L/{len(a)}B vs {len(bl)}L/{len(b)}B)"


def capture(bin_path, cwd, args):
    p = subprocess.run(
        [bin_path] + args,
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    return p.returncode, p.stdout


def measure_once(bin_path, cwd, args):
    p = subprocess.run(
        [MEASURE_BIN, "pipe", cwd, bin_path] + args,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        check=True,
    )
    ms, rss, rc, nbytes = p.stdout.strip().split()
    return float(ms), int(rss), int(rc), int(nbytes)


def build_cases(repo_dir=None):
    cases = []
    tiny_dir = os.path.join(CORPUS_ROOT, "tiny-tree")
    for name, args in [
        ("tiny-tree literal", ["NEO_TREE_HIT", "."]),
        ("tiny-tree -l", ["-l", "NEO_TREE_HIT", "."]),
        ("tiny-tree -c", ["-c", "NEO_TREE_HIT", "."]),
        ("tiny-tree -uuu literal", ["-uuu", "NEO_TREE_HIT", "."]),
        ("tiny-tree --files", ["--files", "."]),
    ]:
        cases.append(("tiny-tree", name, tiny_dir, args, "sorted"))

    dense_dir = os.path.join(CORPUS_ROOT, "dense-match")
    for name, flags in [
        ("dense-match plain", []),
        ("dense-match -n", ["-n"]),
        ("dense-match -c", ["-c"]),
        ("dense-match --count-matches", ["--count-matches"]),
        ("dense-match --json", ["--json"]),
        ("dense-match -o", ["-o"]),
        ("dense-match -v", ["-v"]),
    ]:
        cases.append(("dense-match", name, dense_dir, flags + ["ERROR", "dense.log"], "exact"))

    huge_dir = os.path.join(CORPUS_ROOT, "huge-sparse")
    for name, args in [
        ("huge-sparse literal", ["zq9x-rare-needle", "sparse.txt"]),
        ("huge-sparse -i", ["-i", "ZQ9X-RARE-NEEDLE", "sparse.txt"]),
        ("huge-sparse -l", ["-l", "zq9x-rare-needle", "sparse.txt"]),
        ("huge-sparse -c", ["-c", "zq9x-rare-needle", "sparse.txt"]),
    ]:
        cases.append(("huge-sparse", name, huge_dir, args, "exact"))

    regex_dir = os.path.join(CORPUS_ROOT, "regex-stress")
    for label, flags, pat in STRESS_REGEXES:
        cases.append(
            ("regex-stress", f"regex-stress {label}", regex_dir, flags + [pat, "stress.txt"], "exact")
        )

    if repo_dir:
        for name, args, pmode in [
            ("repo literal 'fn '", ["fn ", "."], "sorted"),
            ("repo -l fn", ["-l", "fn", "."], "sorted"),
            ("repo -c fn", ["-c", "fn", "."], "sorted"),
            ("repo 3-way alt", ["fn |struct |enum ", "."], "sorted"),
            ("repo --files", ["--files", "."], "sorted"),
            ("repo --sort path regex", ["--sort", "path", r"fn [a-z_]+\(", "."], "exact"),
        ]:
            cases.append(("repo", name, repo_dir, args, pmode))

    return cases


def main():
    ap = argparse.ArgumentParser(description="Reproducible piped-stdout + RSS benchmark suite")
    ap.add_argument("--rg", default=shutil.which("rg") or "/usr/bin/rg", help="Path to rg 16.0.0")
    ap.add_argument("--neog", default=os.path.join(REPO_ROOT, "target", "release", "neog"))
    ap.add_argument("--neog-pgo", default=os.path.join(REPO_ROOT, "target", "release", "neog-pgo"))
    ap.add_argument("--bgrep", default=shutil.which("bgrep"), help="Optional path to bgrep binary")
    ap.add_argument("--repo", default=None, help="Optional extra directory tree to benchmark")
    ap.add_argument("--runs", type=int, default=7, help="Interleaved timed runs per case")
    ap.add_argument("--warmup", type=int, default=2, help="Warmup runs per tool")
    ap.add_argument("--filter", default=None, help="Substring filter on case names")
    ap.add_argument("--out", default=None, help="Optional JSON output path")
    args = ap.parse_args()

    tools = [("rg", args.rg)]
    if args.bgrep and os.path.exists(args.bgrep):
        tools.append(("bgrep", args.bgrep))
    if os.path.exists(args.neog):
        tools.append(("neog", args.neog))
    if os.path.exists(args.neog_pgo):
        tools.append(("neog-pgo", args.neog_pgo))
    if len(tools) < 2:
        sys.exit("error: build neog first (cargo build --release -p neog)")

    ensure_measure_binary()
    ensure_corpora()
    machine = machine_info()

    cases = build_cases(args.repo)
    if args.filter:
        cases = [c for c in cases if args.filter in c[1]]

    print(f"Benchmarking {len(cases)} cases ({args.runs} runs, {args.warmup} warmups, piped stdout):")
    for label, path in tools:
        print(f"  {label:<10} -> {path}")

    results = []
    for idx, (suite, name, cwd, cmd_args, pmode) in enumerate(cases, 1):
        is_json = "--json" in cmd_args
        rg_rc, rg_out = capture(tools[0][1], cwd, cmd_args)
        assert rg_rc == 0 and len(rg_out) > 0, f"{name}: rg returned rc={rg_rc}"
        parity = {"rg": "REF"}
        for label, path in tools[1:]:
            rc, out = capture(path, cwd, cmd_args)
            parity[label] = check_parity(rg_rc, rg_out, rc, out, pmode, is_json)

        for _ in range(args.warmup):
            for _, path in tools:
                measure_once(path, cwd, cmd_args)

        ms_samples = {label: [] for label, _ in tools}
        rss_samples = {label: [] for label, _ in tools}
        for _ in range(args.runs):
            for label, path in tools:
                ms, rss_kib, _, _ = measure_once(path, cwd, cmd_args)
                ms_samples[label].append(ms)
                rss_samples[label].append(rss_kib)

        row = {"suite": suite, "name": name, "args": cmd_args, "rg_bytes": len(rg_out), "tools": {}}
        rg_ms = statistics.median(ms_samples["rg"])
        parts = [f"[{idx:02d}/{len(cases)}] {name:<30} rg={rg_ms:7.2f}ms ({statistics.median(rss_samples['rg'])/1024:5.1f}M)"]
        for label, _ in tools:
            med_ms = round(statistics.median(ms_samples[label]), 3)
            med_rss = int(statistics.median(rss_samples[label]))
            row["tools"][label] = {
                "median_ms": med_ms,
                "min_ms": round(min(ms_samples[label]), 3),
                "max_ms": round(max(ms_samples[label]), 3),
                "median_rss_kib": med_rss,
                "parity": parity[label],
            }
            if label != "rg":
                sp = rg_ms / med_ms if med_ms > 0 else 0.0
                par = "" if parity[label] in ("EXACT", "SORTED") else f" [{parity[label]}]"
                parts.append(f"{label}={med_ms:7.2f}ms ({sp:4.2f}x, {med_rss/1024:5.1f}M){par}")
        print(" | ".join(parts), flush=True)
        results.append(row)

    print("\n=== SUITE TOTALS ===")
    suites_seen = []
    for r in results:
        if r["suite"] not in suites_seen:
            suites_seen.append(r["suite"])
    for s in suites_seen:
        rows = [r for r in results if r["suite"] == s]
        rg_tot = sum(r["tools"]["rg"]["median_ms"] for r in rows)
        summary = [f"{s:<14} ({len(rows):2d}): rg={rg_tot:8.2f}ms"]
        for label, _ in tools[1:]:
            tot = sum(r["tools"][label]["median_ms"] for r in rows)
            gm = math.exp(sum(math.log(r["tools"]["rg"]["median_ms"] / r["tools"][label]["median_ms"]) for r in rows) / len(rows))
            summary.append(f"{label}={tot:8.2f}ms ({rg_tot/tot:.2f}x tot, {gm:.2f}x gm)")
        print(" | ".join(summary))

    if args.out:
        with open(args.out, "w") as f:
            json.dump({"machine": machine, "cases": results}, f, indent=2)
        print(f"\nWrote results to {args.out}")


if __name__ == "__main__":
    main()
