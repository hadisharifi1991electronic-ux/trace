"""NAME, designed in Trace: solved in Keysight ADS Momentum.

It makes a workspace NAME_wrk next to this file (substrate, layout, ports),
solves it with Momentum Microwave, and writes ADS_NAME: the S-parameters, how
they compare with Trace's, and log.txt.
"""
import math
import os
import subprocess
import sys
import time
import zipfile
from pathlib import Path

HERE = Path(sys.argv[0]).resolve().parent

#DATA#

OUT = HERE / f"ADS_{NAME}"

JOB = r'''
#JOB#
'''


def db(v):
    return 20 * math.log10(max(abs(v), 1e-12))


def read(p, n):
    """A Touchstone file: frequency in GHz, and S as rows."""
    scale, kind, o, v = 1.0, "MA", [], []
    for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.split("!")[0].strip()
        if line.startswith("#"):
            w = line[1:].upper().split()
            scale = {"HZ": 1e-9, "KHZ": 1e-6, "MHZ": 1e-3, "GHZ": 1.0}[w[0]]
            kind = next(k for k in ("RI", "MA", "DB") if k in w)
        elif line:
            v += [float(x) for x in line.split()]
    for i in range(0, len(v) - 2 * n * n, 1 + 2 * n * n):
        s = []
        for a, b in zip(v[i + 1:i + 1 + 2 * n * n:2], v[i + 2:i + 2 + 2 * n * n:2]):
            if kind == "RI":
                s.append(complex(a, b))
            else:
                m = 10 ** (a / 20) if kind == "DB" else a
                s.append(m * complex(math.cos(math.radians(b)), math.sin(math.radians(b))))
        o.append((v[i] * scale, [s[k * n:k * n + n] for k in range(n)]))
    return o


def between(rows, f):
    """S at `f`, straight between the two next to it in size, dB."""
    near = sorted(rows, key=lambda r: abs(r[0] - f))[:2]
    (fa, a), (fb, b) = sorted(near, key=lambda r: r[0]) if len(near) == 2 else near * 2
    t = 0.0 if fb == fa else min(max((f - fa) / (fb - fa), 0.0), 1.0)
    return [db(x) * (1 - t) + db(y) * t for x, y in zip((r[0] for r in a), (r[0] for r in b))]


def main():
    OUT.mkdir(exist_ok=True)
    (OUT / "trace_em.py").write_text(JOB, encoding="utf-8")
    env = dict(os.environ, PYTHONPATH=str(OUT), PYTHONIOENCODING="utf-8")
    env["QT_LOGGING_RULES"] = "*.debug=false"
    began = time.time()
    with open(OUT / "log.txt", "w", encoding="utf-8") as log:
        def say(t):
            print(t, flush=True)
            log.write(str(t) + "\n")
            log.flush()

        say(f"Python {sys.version.split()[0]}, ADS in {os.environ.get('HPEESOF_DIR', '(not said)')}")
        for step in ("draw", "solve"):
            say(f"== {step}")
            p = subprocess.Popen([sys.executable, str(OUT / "trace_em.py"), step, str(HERE)],
                                 cwd=str(OUT), env=env, stdout=subprocess.PIPE,
                                 stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
            for line in p.stdout:
                say(line.rstrip())
            if p.wait() != 0:
                say(f"{step} stopped ({p.returncode}).")
                break
        found = OUT / f"{NAME}.s{len(PORTS)}p"
        if found.exists():
            got = read(found, len(PORTS))
            say(f"== {len(got)} frequencies, {got[0][0]:.3f} to {got[-1][0]:.3f} GHz, "
                f"{time.time() - began:.0f} s in all")
            say("   GHz   " + "".join(f"  S{k + 1}1: ADS  Trace " for k in range(len(PORTS))) + " (dB)")
            for f, t in TRACE:
                a = between(got, f)
                say(f"  {f:6.2f} " + "".join(f"  {x:8.2f} {y:6.2f} " for x, y in zip(a, t)))
    kept = HERE / f"{NAME}_results.zip"
    with zipfile.ZipFile(kept, "w", zipfile.ZIP_DEFLATED) as z:
        for p in sorted(OUT.iterdir()):
            if p.is_file():
                z.write(p, p.relative_to(HERE))
    print(f"Send this one file: {kept}")


main()
