/* ==========================================================================
 * NEON SYSTEMS // DROP 01.1 — neo-grep (neog)
 * Verified Benchmark Dataset (generated directly from bench/results_evans_desktop.json,
 * 66 cases + the -j1 regex rows — 2026-12-13, Intel i5-10400F, Linux x86_64)
 * ========================================================================== */
(function () {
  'use strict';

  window.NEON_BENCH_DATA = {
  "meta": {
    "project": "neo-grep (neog)",
    "brand": "NEON SYSTEMS",
    "drop": "DROP 01",
    "date": "2026-12-13",
    "commit": "8dd5d11",
    "host": "omarchy-desktop — Intel Core i5-10400F (6C/12T, AVX2/BMI2), 15 GiB RAM, Linux x86_64",
    "harness": "Minimal C harness (CLOCK_MONOTONIC + wait4 ru_maxrss, 1 MiB pipe, 2 warmups + 7 interleaved runs)"
  },
  "tabs": [
    {
      "id": "suite41",
      "label": "41-Case Suite Summary",
      "shortLabel": "41-CASE SUITE",
      "subtitle": "Full neo-grep 41-case stress suite · Piped stdout · 100% exact/sorted parity across all 41 cases",
      "summaryStats": {
        "totalCases": 41,
        "bgrepTotalMs": 615.24,
        "rgTotalMs": 1631.3,
        "bgrepVsRg": 2.65,
        "bgrepGeomean": 2.19,
        "bgrepWinsVsRg": 41,
        "bgrepWinsHead": 4,
        "diffCount": 0,
        "neogTotalMs": 408.41,
        "neogVsRg": 3.99,
        "neogGeomean": 2.74,
        "neogWinsVsRg": 41,
        "neogWinsHead": 37
      },
      "note": "Both neog and bgrep 0.1.7 beat ripgrep 16.0.0 on all 41/41 cases with 100% byte/line parity. neog wins the 41-case grand total at 408.41 ms (3.99× vs rg), ahead of bgrep's 615.24 ms (2.65×). It takes the total of every corpus: tiny-tree (72.17 ms vs bgrep's 86.04 ms), dense-match (138.39 ms vs 287.26 ms), huge-sparse (90.72 ms vs 102.10 ms) and regex-stress (107.13 ms vs 139.84 ms), and leads the 41-case geomean (2.74× vs bgrep's 2.19×). bgrep wins 4 of 41 cases head to head (all of them in regex-stress); neog wins 37.",
      "rows": [
        {
          "name": "tiny-tree (5 cases)",
          "cmd": "50,000 files · literal, -l, -c, -uuu, --files",
          "group": "Preset Summary",
          "caseCount": 5,
          "rgMs": 137.02,
          "bgrepMs": 86.04,
          "rgRss": 8.4,
          "bgrepRss": 6.3,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "isTotal": false,
          "neogMs": 72.17,
          "neogRss": 6.3,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match (7 cases)",
          "cmd": "50 MiB dense.log · plain, -n, -c, --count-matches, --json, -o, -v",
          "group": "Preset Summary",
          "caseCount": 7,
          "rgMs": 990.51,
          "bgrepMs": 287.26,
          "rgRss": 56,
          "bgrepRss": 7.2,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "isTotal": false,
          "neogMs": 138.39,
          "neogRss": 11,
          "neogParity": "EXACT"
        },
        {
          "name": "huge-sparse (4 cases)",
          "cmd": "500 MiB sparse.txt · literal, -i, -l, -c",
          "group": "Preset Summary",
          "caseCount": 4,
          "rgMs": 191.2,
          "bgrepMs": 102.1,
          "rgRss": 402.1,
          "bgrepRss": 6.6,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "isTotal": false,
          "neogMs": 90.72,
          "neogRss": 7.5,
          "neogParity": "EXACT"
        },
        {
          "name": "regex-stress (25 cases)",
          "cmd": "20 MiB stress.txt · 25 real-world regex patterns",
          "group": "Preset Summary",
          "caseCount": 25,
          "rgMs": 312.57,
          "bgrepMs": 139.84,
          "rgRss": 26,
          "bgrepRss": 6.6,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "isTotal": false,
          "neogMs": 107.13,
          "neogRss": 11.4,
          "neogParity": "EXACT"
        },
        {
          "name": "41-Case Grand Total",
          "cmd": "Sum of all 41 cases (tiny-tree + dense-match + huge-sparse + regex-stress)",
          "group": "Grand Total",
          "caseCount": 41,
          "rgMs": 1631.3,
          "bgrepMs": 615.24,
          "rgRss": 65.7,
          "bgrepRss": 6.7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "isTotal": true,
          "neogMs": 408.41,
          "neogRss": 10.3,
          "neogParity": "EXACT"
        }
      ]
    },
    {
      "id": "denseHuge",
      "label": "Dense & 500 MiB",
      "shortLabel": "DENSE & 500 MiB",
      "subtitle": "All 7 dense-match (50 MiB) + 4 huge-sparse (500 MiB) + single-threaded dense-50m -j1",
      "note": "On 500 MiB huge-sparse, neog (7.6 MiB RSS) and bgrep (6.1 MiB) stream bounded buffers for a 66×–83× memory cut vs rg's 506 MiB mmap. On the 50 MiB dense log neog searches the file in chunks on several threads, so its RSS is 7.7–15.6 MiB against rg's 55.9 MiB. neog crushes dense --json (61.39 ms, 10.76× vs rg, 3.13× faster than bgrep) and --count-matches (4.77 ms, 12.55× vs rg), and wins 7 of 7 dense cases head to head against bgrep. On huge-sparse neog wins all four cases (literal, -i, -l, -c) and bgrep wins none, by 1-19%. At -j1 on the dense log neog takes 25.97 ms against bgrep's 26.42 ms.",
      "rows": [
        {
          "name": "dense-match plain",
          "cmd": "ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 49.65,
          "bgrepMs": 19.32,
          "rgRss": 55.9,
          "bgrepRss": 8.1,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 50061514,
          "note": null,
          "neogMs": 18.92,
          "neogRss": 15.6,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match -n",
          "cmd": "-n ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 91.15,
          "bgrepMs": 23.94,
          "rgRss": 56,
          "bgrepRss": 8.3,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 53570705,
          "note": null,
          "neogMs": 22.57,
          "neogRss": 12,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match -c",
          "cmd": "-c ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 27.28,
          "bgrepMs": 5.29,
          "rgRss": 55.9,
          "bgrepRss": 6.7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 7,
          "note": null,
          "neogMs": 4.76,
          "neogRss": 7.8,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match --count-matches",
          "cmd": "--count-matches ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 59.82,
          "bgrepMs": 15.8,
          "rgRss": 56,
          "bgrepRss": 8.6,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 7,
          "note": null,
          "neogMs": 4.77,
          "neogRss": 7.7,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match --json",
          "cmd": "--json ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 660.45,
          "bgrepMs": 192.03,
          "rgRss": 56,
          "bgrepRss": 5.7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 145392454,
          "note": null,
          "neogMs": 61.39,
          "neogRss": 11.5,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match -o",
          "cmd": "-o ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 80.01,
          "bgrepMs": 21.47,
          "rgRss": 56,
          "bgrepRss": 6.2,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 3098784,
          "note": null,
          "neogMs": 19.91,
          "neogRss": 11.8,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-match -v",
          "cmd": "-v ERROR dense.log",
          "group": "dense-match (50 MiB)",
          "rgMs": 22.15,
          "bgrepMs": 9.41,
          "rgRss": 55.9,
          "bgrepRss": 6.9,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 2367331,
          "note": null,
          "neogMs": 6.08,
          "neogRss": 10.6,
          "neogParity": "EXACT"
        },
        {
          "name": "huge-sparse literal",
          "cmd": "zq9x-rare-needle sparse.txt",
          "group": "huge-sparse (500 MiB)",
          "rgMs": 40.82,
          "bgrepMs": 32.03,
          "rgRss": 506,
          "bgrepRss": 6.1,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 230,
          "note": null,
          "neogMs": 27.37,
          "neogRss": 7.6,
          "neogParity": "EXACT"
        },
        {
          "name": "huge-sparse -i",
          "cmd": "-i ZQ9X-RARE-NEEDLE sparse.txt",
          "group": "huge-sparse (500 MiB)",
          "rgMs": 93.53,
          "bgrepMs": 33.56,
          "rgRss": 506.1,
          "bgrepRss": 6.3,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 230,
          "note": null,
          "neogMs": 28.11,
          "neogRss": 7.8,
          "neogParity": "EXACT"
        },
        {
          "name": "huge-sparse -l",
          "cmd": "-l zq9x-rare-needle sparse.txt",
          "group": "huge-sparse (500 MiB)",
          "rgMs": 8.25,
          "bgrepMs": 6.53,
          "rgRss": 90.2,
          "bgrepRss": 7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 11,
          "note": null,
          "neogMs": 6.47,
          "neogRss": 7,
          "neogParity": "EXACT"
        },
        {
          "name": "huge-sparse -c",
          "cmd": "-c zq9x-rare-needle sparse.txt",
          "group": "huge-sparse (500 MiB)",
          "rgMs": 48.6,
          "bgrepMs": 29.98,
          "rgRss": 505.9,
          "bgrepRss": 7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 2,
          "note": null,
          "neogMs": 28.77,
          "neogRss": 7.8,
          "neogParity": "EXACT"
        },
        {
          "name": "dense-50m -j1 ERROR",
          "cmd": "-j 1 ERROR dense.log",
          "group": "single-thread (-j1)",
          "rgMs": 49.41,
          "bgrepMs": 26.42,
          "rgRss": 55.9,
          "bgrepRss": 5.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 50061514,
          "note": null,
          "neogMs": 25.97,
          "neogRss": 7.1,
          "neogParity": "EXACT"
        }
      ]
    },
    {
      "id": "tinyTree",
      "label": "50k-File Tree",
      "shortLabel": "50K-FILE TREE",
      "subtitle": "50,000-file directory walk & search · neog wins 5/5 wall time and 4/5 peak RSS",
      "note": "neog sweeps all 5/5 cases on the 50,000-file tree, led by --files at 4.10 ms (3.39× faster than rg's 13.91 ms and 1.58× faster than bgrep's 6.49 ms). Average peak RSS is 6.3 MiB for neog, 6.3 MiB for bgrep and 8.4 MiB for rg; neog_walk's traversal is allocation-budgeted (+2 heap allocations per 1,000 walked files).",
      "rows": [
        {
          "name": "tiny-tree literal",
          "cmd": "NEO_TREE_HIT .",
          "group": "tiny-tree (50k files)",
          "rgMs": 28.39,
          "bgrepMs": 17.72,
          "rgRss": 8.5,
          "bgrepRss": 6.5,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 149424,
          "note": null,
          "neogMs": 15.19,
          "neogRss": 6.2,
          "neogParity": "SORTED"
        },
        {
          "name": "tiny-tree -l",
          "cmd": "-l NEO_TREE_HIT .",
          "group": "tiny-tree (50k files)",
          "rgMs": 31.7,
          "bgrepMs": 19.3,
          "rgRss": 8.3,
          "bgrepRss": 6.5,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 78650,
          "note": null,
          "neogMs": 15.94,
          "neogRss": 6.2,
          "neogParity": "SORTED"
        },
        {
          "name": "tiny-tree -c",
          "cmd": "-c NEO_TREE_HIT .",
          "group": "tiny-tree (50k files)",
          "rgMs": 29.33,
          "bgrepMs": 18.52,
          "rgRss": 8.4,
          "bgrepRss": 6.6,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 85150,
          "note": null,
          "neogMs": 15.1,
          "neogRss": 6.4,
          "neogParity": "SORTED"
        },
        {
          "name": "tiny-tree -uuu literal",
          "cmd": "-uuu NEO_TREE_HIT .",
          "group": "tiny-tree (50k files)",
          "rgMs": 33.69,
          "bgrepMs": 24,
          "rgRss": 7.6,
          "bgrepRss": 5.4,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 232039,
          "note": null,
          "neogMs": 21.84,
          "neogRss": 6.3,
          "neogParity": "SORTED"
        },
        {
          "name": "tiny-tree --files",
          "cmd": "--files .",
          "group": "tiny-tree (50k files)",
          "rgMs": 13.91,
          "bgrepMs": 6.49,
          "rgRss": 9.2,
          "bgrepRss": 6.4,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 784700,
          "note": null,
          "neogMs": 4.1,
          "neogRss": 6.2,
          "neogParity": "SORTED"
        }
      ]
    },
    {
      "id": "realRust",
      "label": "Real Rust Trees",
      "shortLabel": "REAL RUST TREES",
      "subtitle": "rust-3.9k (76 MiB) + crates-65k (1.22 GiB) · searches over real Rust source trees",
      "note": "On real Rust trees neog is ahead of bgrep 0.1.7 on 4 of the 8 'fn ', -l, -c and 3-way-alt cases; bgrep leads rust-3.9k literal 'fn ', rust-3.9k -l fn, rust-3.9k -c fn, rust-3.9k 3-way alt by 1-6% (under 1 ms each). --sort path: neog sorts in parallel behind a bounded reorder window, 218.16 ms on crates-65k against bgrep's 233.69 ms and rg's 670.63 ms (3.07× vs rg), and 13.20 ms on rust-3.9k (2.69× vs rg, 1.15× faster than bgrep's 15.22 ms). The cost is memory: 10.6 MiB on rust-3.9k (rg: 6.1, bgrep: 13.1) and 30.0 MiB on crates-65k (rg: 22.0, bgrep: 31.8). neog uses lower peak RSS than bgrep on 4/6 rust-3.9k cases and beats it on --files across both repos (1.97 ms & 13.11 ms) and stays 100% byte-identical on crates-65k \\w{5} at 85.7 MiB RSS, where bgrep leaked +6,539 extra lines from binary NUL-containing test fixtures (at 126.0 MiB RSS). On \\w{5}, which has no literal to skip with, neog takes 0.99× of rg's time (674.64 ms vs 679.70 ms). crates-65k is a fixed copy of ~/.cargo/registry/src (78,310 files, 1.22 GiB) that every tool searched.",
      "rows": [
        {
          "name": "rust-3.9k literal 'fn '",
          "cmd": "'fn ' .",
          "group": "rust-3.9k (3,887 files, 76 MiB)",
          "rgMs": 11.79,
          "bgrepMs": 9.22,
          "rgRss": 9.5,
          "bgrepRss": 9.6,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 5890634,
          "note": null,
          "neogMs": 9.73,
          "neogRss": 9.4,
          "neogParity": "SORTED"
        },
        {
          "name": "rust-3.9k -l fn",
          "cmd": "-l fn .",
          "group": "rust-3.9k (3,887 files, 76 MiB)",
          "rgMs": 9.83,
          "bgrepMs": 6.37,
          "rgRss": 7.7,
          "bgrepRss": 7,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 63711,
          "note": null,
          "neogMs": 6.43,
          "neogRss": 8.7,
          "neogParity": "SORTED"
        },
        {
          "name": "rust-3.9k -c fn",
          "cmd": "-c fn .",
          "group": "rust-3.9k (3,887 files, 76 MiB)",
          "rgMs": 10.71,
          "bgrepMs": 7.37,
          "rgRss": 7.7,
          "bgrepRss": 9.2,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 67024,
          "note": null,
          "neogMs": 7.77,
          "neogRss": 9.1,
          "neogParity": "SORTED"
        },
        {
          "name": "rust-3.9k 3-way alt",
          "cmd": "'fn |struct |enum ' .",
          "group": "rust-3.9k (3,887 files, 76 MiB)",
          "rgMs": 12.41,
          "bgrepMs": 11.53,
          "rgRss": 9.8,
          "bgrepRss": 10,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 6572709,
          "note": null,
          "neogMs": 12.23,
          "neogRss": 9.8,
          "neogParity": "SORTED"
        },
        {
          "name": "rust-3.9k --files",
          "cmd": "--files .",
          "group": "rust-3.9k (3,887 files, 76 MiB)",
          "rgMs": 5.08,
          "bgrepMs": 2.04,
          "rgRss": 6.9,
          "bgrepRss": 5.1,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 223095,
          "note": null,
          "neogMs": 1.97,
          "neogRss": 5.7,
          "neogParity": "SORTED"
        },
        {
          "name": "rust-3.9k --sort path",
          "cmd": "--sort path 'fn [a-z_]+\\(' .",
          "group": "rust-3.9k (3,887 files, 76 MiB)",
          "rgMs": 35.45,
          "bgrepMs": 15.22,
          "rgRss": 6.1,
          "bgrepRss": 13.1,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1200614,
          "note": null,
          "neogMs": 13.2,
          "neogRss": 10.6,
          "neogParity": "EXACT"
        },
        {
          "name": "crates-65k literal 'fn '",
          "cmd": "'fn ' .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 135.56,
          "bgrepMs": 107.98,
          "rgRss": 42.6,
          "bgrepRss": 29.8,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 112366952,
          "note": null,
          "neogMs": 104.17,
          "neogRss": 29.9,
          "neogParity": "SORTED"
        },
        {
          "name": "crates-65k -l fn",
          "cmd": "-l fn .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 112.76,
          "bgrepMs": 72.17,
          "rgRss": 33.6,
          "bgrepRss": 21.2,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 1961128,
          "note": null,
          "neogMs": 70,
          "neogRss": 21.6,
          "neogParity": "SORTED"
        },
        {
          "name": "crates-65k -c fn",
          "cmd": "-c fn .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 126.5,
          "bgrepMs": 89.95,
          "rgRss": 34.3,
          "bgrepRss": 22.4,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 2067732,
          "note": null,
          "neogMs": 85.23,
          "neogRss": 21.5,
          "neogParity": "SORTED"
        },
        {
          "name": "crates-65k 3-way alt",
          "cmd": "'fn |struct |enum ' .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 157.15,
          "bgrepMs": 119.97,
          "rgRss": 45.2,
          "bgrepRss": 31.1,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 140505505,
          "note": null,
          "neogMs": 119.09,
          "neogRss": 32.4,
          "neogParity": "SORTED"
        },
        {
          "name": "crates-65k --files",
          "cmd": "--files .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 29.99,
          "bgrepMs": 17.62,
          "rgRss": 15,
          "bgrepRss": 8.6,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 3613799,
          "note": null,
          "neogMs": 13.11,
          "neogRss": 7.3,
          "neogParity": "SORTED"
        },
        {
          "name": "crates-65k --sort path",
          "cmd": "--sort path 'fn [a-z_]+\\(' .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 670.63,
          "bgrepMs": 233.69,
          "rgRss": 22,
          "bgrepRss": 31.8,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 56037228,
          "note": null,
          "neogMs": 218.16,
          "neogRss": 30,
          "neogParity": "EXACT"
        },
        {
          "name": "crates-65k regex \\w{5}",
          "cmd": "'\\w{5}' .",
          "group": "crates-65k (78,310 files, 1.22 GiB)",
          "rgMs": 679.7,
          "bgrepMs": 735.03,
          "rgRss": 141.6,
          "bgrepRss": 126,
          "bgrepParity": "DIFF",
          "bgrepParityNote": "DIFF (+6,539 binary lines)",
          "outBytes": 1819938202,
          "note": null,
          "neogMs": 674.64,
          "neogRss": 85.7,
          "neogParity": "SORTED"
        }
      ]
    },
    {
      "id": "compressed",
      "label": "Compressed (-z) & -j1 Regex",
      "shortLabel": "-z & -j1 REGEX",
      "subtitle": "40 .zst/.gz files (tree vs flat dir) + 3 regex patterns at -j1 and at the default thread count",
      "note": "Compressed input: .gz files and .zst files of up to 2 MiB compressed and 2 MiB decoded are decoded in process (flate2, and libzstd for .zst); larger or unusual .zst files go through a `zstd` child process. (1) .gz: neog takes 6.39 ms on the tree and 6.74 ms on the flat directory against rg's 11.14 ms/11.25 ms and bgrep's 8.99 ms/42.51 ms. (2) .zst: neog takes 4.06 ms on the tree and 4.40 ms flat against rg's 11.68 ms/11.67 ms and bgrep's 5.55 ms/22.25 ms. (3) At -j1 on 20 MiB regex-stress neog beats bgrep on 3/3 patterns (ticket, icase-alt, long-token). At the default thread count (-j12) neog leads bgrep on 3/3 (ticket, icase-alt, long-token).",
      "rows": [
        {
          "name": "tree zst-40 -z 'fn '",
          "cmd": "-z 'fn ' .",
          "group": "Compressed Tree (10 subdirs)",
          "rgMs": 11.68,
          "bgrepMs": 5.55,
          "rgRss": 7.6,
          "bgrepRss": 14.1,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 1027134,
          "note": null,
          "neogMs": 4.06,
          "neogRss": 12.7,
          "neogParity": "SORTED"
        },
        {
          "name": "tree zst-40 -z -c 'fn '",
          "cmd": "-z -c 'fn ' .",
          "group": "Compressed Tree (10 subdirs)",
          "rgMs": 11.48,
          "bgrepMs": 5.37,
          "rgRss": 7.2,
          "bgrepRss": 14.1,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 1091,
          "note": null,
          "neogMs": 3.88,
          "neogRss": 12.5,
          "neogParity": "SORTED"
        },
        {
          "name": "tree gz-40 -z 'fn '",
          "cmd": "-z 'fn ' .",
          "group": "Compressed Tree (10 subdirs)",
          "rgMs": 11.14,
          "bgrepMs": 8.99,
          "rgRss": 7.7,
          "bgrepRss": 10.5,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 1013059,
          "note": null,
          "neogMs": 6.39,
          "neogRss": 10.2,
          "neogParity": "SORTED"
        },
        {
          "name": "tree gz-40 -z -c 'fn '",
          "cmd": "-z -c 'fn ' .",
          "group": "Compressed Tree (10 subdirs)",
          "rgMs": 10.91,
          "bgrepMs": 9.04,
          "rgRss": 7.3,
          "bgrepRss": 10.2,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 1052,
          "note": null,
          "neogMs": 6.18,
          "neogRss": 9.7,
          "neogParity": "SORTED"
        },
        {
          "name": "flat zst-40 -z 'fn '",
          "cmd": "-z 'fn ' .",
          "group": "Compressed Flat (1 dir)",
          "rgMs": 11.67,
          "bgrepMs": 22.25,
          "rgRss": 7.4,
          "bgrepRss": 6,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 942684,
          "note": null,
          "neogMs": 4.4,
          "neogRss": 14.1,
          "neogParity": "SORTED"
        },
        {
          "name": "flat zst-40 -z -c 'fn '",
          "cmd": "-z -c 'fn ' .",
          "group": "Compressed Flat (1 dir)",
          "rgMs": 11.36,
          "bgrepMs": 21.37,
          "rgRss": 7.2,
          "bgrepRss": 6,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 857,
          "note": null,
          "neogMs": 4.13,
          "neogRss": 13.8,
          "neogParity": "SORTED"
        },
        {
          "name": "flat gz-40 -z 'fn '",
          "cmd": "-z 'fn ' .",
          "group": "Compressed Flat (1 dir)",
          "rgMs": 11.25,
          "bgrepMs": 42.51,
          "rgRss": 7.6,
          "bgrepRss": 5.5,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 928609,
          "note": null,
          "neogMs": 6.74,
          "neogRss": 11.1,
          "neogParity": "SORTED"
        },
        {
          "name": "flat gz-40 -z -c 'fn '",
          "cmd": "-z -c 'fn ' .",
          "group": "Compressed Flat (1 dir)",
          "rgMs": 10.76,
          "bgrepMs": 42.14,
          "rgRss": 7.3,
          "bgrepRss": 5.5,
          "bgrepParity": "SORTED",
          "bgrepParityNote": null,
          "outBytes": 818,
          "note": null,
          "neogMs": 6.38,
          "neogRss": 10.6,
          "neogParity": "SORTED"
        },
        {
          "name": "regex -j1 ticket",
          "cmd": "-j1 '[A-Z]{2}-[0-9]{4}' stress.txt  (at -j12: bgrep 5.34 ms vs neog 4.51 ms)",
          "group": "-j1 vs -j12 Regex (20 MiB)",
          "rgMs": 14.45,
          "bgrepMs": 10.51,
          "rgRss": null,
          "bgrepRss": null,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "j12Compare": {
            "bgrepMs": 5.34,
            "neogMs": 4.51
          },
          "neogMs": 7.56,
          "neogRss": null,
          "neogParity": "EXACT"
        },
        {
          "name": "regex -j1 icase-alt",
          "cmd": "-j1 'timeout|refused|reset' stress.txt  (at -j12: bgrep 4.03 ms vs neog 3.84 ms)",
          "group": "-j1 vs -j12 Regex (20 MiB)",
          "rgMs": 8.21,
          "bgrepMs": 6.93,
          "rgRss": null,
          "bgrepRss": null,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "j12Compare": {
            "bgrepMs": 4.03,
            "neogMs": 3.84
          },
          "neogMs": 6.78,
          "neogRss": null,
          "neogParity": "EXACT"
        },
        {
          "name": "regex -j1 long-token",
          "cmd": "-j1 '[A-Za-z0-9]{40,}' stress.txt  (at -j12: bgrep 15.27 ms vs neog 4.51 ms)",
          "group": "-j1 vs -j12 Regex (20 MiB)",
          "rgMs": 36.56,
          "bgrepMs": 50.34,
          "rgRss": null,
          "bgrepRss": null,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "j12Compare": {
            "bgrepMs": 15.27,
            "neogMs": 4.51
          },
          "neogMs": 11.41,
          "neogRss": null,
          "neogParity": "EXACT"
        }
      ]
    },
    {
      "id": "regex25",
      "label": "All 25 Regex Stress",
      "shortLabel": "ALL 25 REGEX",
      "subtitle": "All 25 regex-stress patterns on 20 MiB stress.txt · 100% exact parity · Both beat rg 25/25",
      "note": "All 25 regex patterns match rg 16.0.0 byte-for-byte. Both bgrep (139.84 ms total, 2.13× geomean) and neog (107.13 ms total, 2.58× geomean) beat rg (312.57 ms) 25/25. Peak RSS: rg 26.0 MiB, bgrep 6.6 MiB, neog 11.4 MiB on average (patterns that split the file across threads sit between 8.7 and 16.8 MiB). neog wins 21/25 head to head; bgrep wins icase-warning, word-data, email, todo-comment by 3-12% (under 1 ms each); on long-token ([A-Za-z0-9]{40,}) neog is well ahead at 4.59 ms vs bgrep's 15.23 ms and rg's 36.53 ms (7.96×).",
      "rows": [
        {
          "name": "err-code",
          "cmd": "'ERR[0-9]{3}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 11.22,
          "bgrepMs": 5.06,
          "rgRss": 26,
          "bgrepRss": 7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 3509320,
          "note": null,
          "neogMs": 4.19,
          "neogRss": 12.9,
          "neogParity": "EXACT"
        },
        {
          "name": "ticket",
          "cmd": "'[A-Z]{2}-[0-9]{4}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 14.51,
          "bgrepMs": 5.36,
          "rgRss": 26,
          "bgrepRss": 7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 3566830,
          "note": null,
          "neogMs": 4.53,
          "neogRss": 12.6,
          "neogParity": "EXACT"
        },
        {
          "name": "icase-warning",
          "cmd": "-i warning stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 9.18,
          "bgrepMs": 3.72,
          "rgRss": 26,
          "bgrepRss": 6.1,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 2277067,
          "note": null,
          "neogMs": 3.84,
          "neogRss": 11.2,
          "neogParity": "EXACT"
        },
        {
          "name": "word-data",
          "cmd": "-w data stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 7.42,
          "bgrepMs": 3.45,
          "rgRss": 26,
          "bgrepRss": 6.2,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1881373,
          "note": null,
          "neogMs": 3.65,
          "neogRss": 11,
          "neogParity": "EXACT"
        },
        {
          "name": "alt-levels",
          "cmd": "'error|warn|fatal' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 7.31,
          "bgrepMs": 3.79,
          "rgRss": 26,
          "bgrepRss": 6.2,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1437281,
          "note": null,
          "neogMs": 3.72,
          "neogRss": 10.5,
          "neogParity": "EXACT"
        },
        {
          "name": "inner-literal",
          "cmd": "'fn [a-z_]+_handler' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 12.44,
          "bgrepMs": 6.61,
          "rgRss": 26.1,
          "bgrepRss": 7.1,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 4247415,
          "note": null,
          "neogMs": 5.33,
          "neogRss": 13.5,
          "neogParity": "EXACT"
        },
        {
          "name": "ipv4",
          "cmd": "'[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 13.32,
          "bgrepMs": 5.76,
          "rgRss": 26,
          "bgrepRss": 6.9,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 4748870,
          "note": null,
          "neogMs": 5.52,
          "neogRss": 14.4,
          "neogParity": "EXACT"
        },
        {
          "name": "hash8",
          "cmd": "'\\b[a-f0-9]{8}\\b' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 36.25,
          "bgrepMs": 16.46,
          "rgRss": 26,
          "bgrepRss": 6.5,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 2438214,
          "note": null,
          "neogMs": 7.07,
          "neogRss": 11.5,
          "neogParity": "EXACT"
        },
        {
          "name": "http-verb",
          "cmd": "'(GET|POST|PUT) /api/v[0-9]/[a-z]+' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 10.46,
          "bgrepMs": 5.11,
          "rgRss": 26.1,
          "bgrepRss": 6.8,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 2790515,
          "note": null,
          "neogMs": 4.33,
          "neogRss": 12.4,
          "neogParity": "EXACT"
        },
        {
          "name": "let-mut",
          "cmd": "'let mut [a-z_]+' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 9.61,
          "bgrepMs": 4.59,
          "rgRss": 26,
          "bgrepRss": 6.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1496162,
          "note": null,
          "neogMs": 3.62,
          "neogRss": 9.8,
          "neogParity": "EXACT"
        },
        {
          "name": "ctor",
          "cmd": "'[A-Za-z_][A-Za-z0-9_]*::new' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 15.25,
          "bgrepMs": 6.25,
          "rgRss": 26.1,
          "bgrepRss": 7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 3103619,
          "note": null,
          "neogMs": 4.92,
          "neogRss": 12.3,
          "neogParity": "EXACT"
        },
        {
          "name": "timestamp",
          "cmd": "'[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 17.28,
          "bgrepMs": 6.86,
          "rgRss": 26,
          "bgrepRss": 7.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 6786798,
          "note": null,
          "neogMs": 5.89,
          "neogRss": 16.8,
          "neogParity": "EXACT"
        },
        {
          "name": "icase-alt",
          "cmd": "-i 'timeout|refused|reset' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 19.52,
          "bgrepMs": 5.19,
          "rgRss": 26.1,
          "bgrepRss": 6.3,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1994055,
          "note": null,
          "neogMs": 4.22,
          "neogRss": 11.7,
          "neogParity": "EXACT"
        },
        {
          "name": "user-id",
          "cmd": "'user_id=[0-9]+' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 8.8,
          "bgrepMs": 4.93,
          "rgRss": 26,
          "bgrepRss": 6.9,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 3636138,
          "note": null,
          "neogMs": 4.44,
          "neogRss": 13.1,
          "neogParity": "EXACT"
        },
        {
          "name": "word-error",
          "cmd": "-w error stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 5.49,
          "bgrepMs": 3.38,
          "rgRss": 26,
          "bgrepRss": 7,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 738113,
          "note": null,
          "neogMs": 3.29,
          "neogRss": 9.7,
          "neogParity": "EXACT"
        },
        {
          "name": "unsafe-block",
          "cmd": "'unsafe\\s*\\{' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 5.69,
          "bgrepMs": 3.61,
          "rgRss": 26,
          "bgrepRss": 6.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 592195,
          "note": null,
          "neogMs": 3.54,
          "neogRss": 9.3,
          "neogParity": "EXACT"
        },
        {
          "name": "email",
          "cmd": "'\\w+@\\w+\\.com' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 10.3,
          "bgrepMs": 4.61,
          "rgRss": 26.5,
          "bgrepRss": 6.5,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1357755,
          "note": null,
          "neogMs": 5.16,
          "neogRss": 12.3,
          "neogParity": "EXACT"
        },
        {
          "name": "error-type",
          "cmd": "'[A-Z][a-z]+Error' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 16.35,
          "bgrepMs": 5.37,
          "rgRss": 26,
          "bgrepRss": 6.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 933689,
          "note": null,
          "neogMs": 3.54,
          "neogRss": 9.3,
          "neogParity": "EXACT"
        },
        {
          "name": "hex-addr",
          "cmd": "'0x[0-9a-fA-F]{8}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 5.82,
          "bgrepMs": 3.79,
          "rgRss": 26,
          "bgrepRss": 6.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1924864,
          "note": null,
          "neogMs": 3.71,
          "neogRss": 11,
          "neogParity": "EXACT"
        },
        {
          "name": "todo-comment",
          "cmd": "'^\\s*//.*TODO' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 9.17,
          "bgrepMs": 3.53,
          "rgRss": 26,
          "bgrepRss": 6.3,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 743691,
          "note": null,
          "neogMs": 3.69,
          "neogRss": 9.9,
          "neogParity": "EXACT"
        },
        {
          "name": "long-token",
          "cmd": "'[A-Za-z0-9]{40,}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 36.53,
          "bgrepMs": 15.23,
          "rgRss": 26,
          "bgrepRss": 6.3,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1293816,
          "note": null,
          "neogMs": 4.59,
          "neogRss": 9.9,
          "neogParity": "EXACT"
        },
        {
          "name": "prefixed-ident",
          "cmd": "'(foo|bar|baz)_[a-z]{3,6}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 8.02,
          "bgrepMs": 4.11,
          "rgRss": 26,
          "bgrepRss": 6.4,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 616446,
          "note": null,
          "neogMs": 3.57,
          "neogRss": 8.7,
          "neogParity": "EXACT"
        },
        {
          "name": "icase-conn",
          "cmd": "-i 'connection (lost|closed)' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 9.46,
          "bgrepMs": 4.95,
          "rgRss": 26,
          "bgrepRss": 6.6,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1371152,
          "note": null,
          "neogMs": 3.9,
          "neogRss": 10.9,
          "neogParity": "EXACT"
        },
        {
          "name": "http-status",
          "cmd": "'status=(4|5)[0-9]{2}' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 7.04,
          "bgrepMs": 4.35,
          "rgRss": 26,
          "bgrepRss": 6.5,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 1797415,
          "note": null,
          "neogMs": 3.65,
          "neogRss": 10.9,
          "neogParity": "EXACT"
        },
        {
          "name": "impl-generic",
          "cmd": "'\\bimpl<[A-Z]>' stress.txt",
          "group": "regex-stress (20 MiB)",
          "rgMs": 6.13,
          "bgrepMs": 3.77,
          "rgRss": 26.1,
          "bgrepRss": 6.6,
          "bgrepParity": "EXACT",
          "bgrepParityNote": null,
          "outBytes": 718890,
          "note": null,
          "neogMs": 3.24,
          "neogRss": 9.4,
          "neogParity": "EXACT"
        }
      ]
    }
  ],
  "rssHighlights": [
    {
      "title": "huge-sparse literal",
      "workload": "500 MiB single file · rare needle",
      "rg": 506,
      "bgrep": 6.1,
      "callout": "66×–83× less than rg",
      "note": "Bounded streaming buffers eliminate rg's 506 MiB mmap RSS spike.",
      "winner": "bgrep",
      "neog": 7.6
    },
    {
      "title": "dense-match --json",
      "workload": "50 MiB log · 145 MB JSON output",
      "rg": 56,
      "bgrep": 5.7,
      "callout": "4.9× less RSS · 10.8× faster",
      "note": "neog cuts RSS 4.9× vs rg while running 3.1× faster than bgrep; it searches the file in chunks on several threads, so its buffers cost more than bgrep's.",
      "winner": "bgrep",
      "neog": 11.5
    },
    {
      "title": "tiny-tree --files",
      "workload": "50,000-file directory walk",
      "rg": 9.2,
      "bgrep": 6.4,
      "callout": "Lowest RSS + fastest (4.10 ms)",
      "note": "neog_walk holds +2 heap allocs per 1,000 walked files.",
      "winner": "neog",
      "neog": 6.2
    },
    {
      "title": "rust-3.9k --sort path",
      "workload": "3,887 files · 1.2 MB sorted output",
      "rg": 6.1,
      "bgrep": 13.1,
      "callout": "1.2× lower than bgrep",
      "note": "Parallel --sort buffers out-of-order results in a bounded window; rg's single-threaded sort stays lowest.",
      "winner": "neog",
      "neog": 10.6
    },
    {
      "title": "crates-65k literal 'fn '",
      "workload": "78,310 files · 1.22 GiB Rust registry",
      "rg": 42.6,
      "bgrep": 29.8,
      "callout": "Level with bgrep · 1.4× less than rg",
      "note": "neog and bgrep peak within 0.1 MiB of each other on standard parallel searches of this tree; rg peaks at 43 MiB.",
      "winner": "bgrep",
      "neog": 29.9
    },
    {
      "title": "crates-65k regex \\w{5}",
      "workload": "78,310 files · ~1.8 GB output",
      "rg": 141.6,
      "bgrep": 126,
      "callout": "1.7× less than rg · 1.5× less than bgrep",
      "note": "neog stays 100% parity-exact while bgrep leaked +6,539 binary lines.",
      "winner": "neog",
      "neog": 85.7
    }
  ],
  "binaries": [
    {
      "name": "bgrep 0.1.7",
      "tag": "AVX2-ONLY (x86_64-v3)",
      "bytes": 3116040,
      "mib": 2.97,
      "deps": [
        "libc.so.6",
        "libm.so.6"
      ],
      "notes": "Omits CJK encoding tables (~700 KB) & unwind tables; separate baseline binary needed for pre-AVX2 CPUs.",
      "cls": "bgrep",
      "featured": false
    },
    {
      "name": "neog",
      "tag": "RELEASE",
      "bytes": 3999232,
      "mib": 3.81,
      "deps": [
        "libc.so.6",
        "libgcc_s.so.1"
      ],
      "notes": "The binary the release archives ship, built with fat LTO, one codegen unit and profile-guided optimization (cargo xtask build-pgo --no-bolt). Full WHATWG/CJK encoding_rs + runtime CPUID SIMD dispatch + in-process gzip and zstd (libzstd, C); 6% smaller than rg, 862 KiB larger than bgrep. unsafe only in neog_sys (4 SIMD blocks); #![forbid(unsafe_code)] in every other crate.",
      "cls": "neog",
      "featured": true
    },
    {
      "name": "rg 16.0.0",
      "tag": "SYSTEM REFERENCE",
      "bytes": 4268912,
      "mib": 4.07,
      "deps": [
        "libc.so.6",
        "libgcc_s.so.1",
        "libpcre2-8.so.0"
      ],
      "notes": "Dynamically links system libpcre2-8; uses unsafe SIMD intrinsics and mmap.",
      "cls": "rg",
      "featured": false
    }
  ],
  "parityMatrix": {
    "oracle": {
      "total": 1379,
      "neog": {
        "strictPass": 1379,
        "strictPct": 100,
        "funcPass": 1379,
        "funcPct": 100,
        "stderrOnlyDiffs": 0,
        "funcDiffs": 0
      },
      "bgrep": {
        "strictPass": 1005,
        "strictPct": 72.9,
        "funcPass": 1113,
        "funcPct": 80.7,
        "stderrOnlyDiffs": 108,
        "funcDiffs": 266
      }
    },
    "rows": [
      {
        "feature": "Strict Oracle (stdout + stderr + exit)",
        "rg": {
          "status": "yes",
          "text": "Reference (16.0.0)"
        },
        "neog": {
          "status": "yes",
          "text": "1,379 / 1,379 (100.0%)"
        },
        "bgrep": {
          "status": "partial",
          "text": "1,005 / 1,379 (72.9%)"
        }
      },
      {
        "feature": "Functional Parity (stdout + exit code)",
        "rg": {
          "status": "yes",
          "text": "Reference (16.0.0)"
        },
        "neog": {
          "status": "yes",
          "text": "1,379 / 1,379 (100.0%)"
        },
        "bgrep": {
          "status": "partial",
          "text": "1,113 / 1,379 (80.7%)"
        }
      },
      {
        "feature": "Memory Safety (unsafe / C)",
        "rg": {
          "status": "no",
          "text": "No (unsafe SIMD / mmap)"
        },
        "neog": {
          "status": "partial",
          "text": "Partial (4 SIMD unsafe blocks in neog_sys, forbid elsewhere; C: mimalloc, libzstd)"
        },
        "bgrep": {
          "status": "yes",
          "text": "Yes (0 unsafe, 0 C)"
        }
      },
      {
        "feature": "Full WHATWG / CJK Encodings",
        "rg": {
          "status": "yes",
          "text": "Yes (encoding_rs)"
        },
        "neog": {
          "status": "yes",
          "text": "Yes (full WHATWG + CJK)"
        },
        "bgrep": {
          "status": "no",
          "text": "No (omits CJK ~700 KB)"
        }
      },
      {
        "feature": "--pre / --pre-glob Preprocessors",
        "rg": {
          "status": "yes",
          "text": "Yes"
        },
        "neog": {
          "status": "yes",
          "text": "Yes"
        },
        "bgrep": {
          "status": "no",
          "text": "No (19 oracle diffs)"
        }
      },
      {
        "feature": "-z Compressed Formats",
        "rg": {
          "status": "yes",
          "text": "7 formats (subproc)"
        },
        "neog": {
          "status": "yes",
          "text": "7 formats (.gz, .zst up to 2 MiB in-process; rest subproc)"
        },
        "bgrep": {
          "status": "partial",
          "text": ".gz / .zst only (in-process)"
        }
      },
      {
        "feature": "-P PCRE2 (Lookaround & Backrefs)",
        "rg": {
          "status": "yes",
          "text": "Yes (libpcre2-8)"
        },
        "neog": {
          "status": "no",
          "text": "Deferred (Phase 2)"
        },
        "bgrep": {
          "status": "yes",
          "text": "Yes (pure safe Blood)"
        }
      },
      {
        "feature": "Parallel --sort path",
        "rg": {
          "status": "no",
          "text": "No (1 thread)"
        },
        "neog": {
          "status": "yes",
          "text": "Yes (bounded reorder window)"
        },
        "bgrep": {
          "status": "yes",
          "text": "Yes (bounded frontier)"
        }
      },
      {
        "feature": "Parallel Single-File Search",
        "rg": {
          "status": "no",
          "text": "No (mmap, 1 thread)"
        },
        "neog": {
          "status": "yes",
          "text": "Yes (split by file size, up to 6 threads)"
        },
        "bgrep": {
          "status": "yes",
          "text": "Yes (128–256 KiB chunks)"
        }
      },
      {
        "feature": "0-Alloc Hot Path Budget",
        "rg": {
          "status": "no",
          "text": "Unbounded"
        },
        "neog": {
          "status": "yes",
          "text": "0/search, +2/1k walk files"
        },
        "bgrep": {
          "status": "partial",
          "text": "Pooled buffers"
        }
      }
    ]
  }
};
})();
