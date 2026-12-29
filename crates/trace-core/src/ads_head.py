import math
import os
import re
import sys
import time
import traceback
from pathlib import Path

#DATA#

HERE = Path(sys.argv[0]).resolve().parent
OUT = HERE / f"ADS_{NAME}"
DATA = OUT / "data"
DATA.mkdir(parents=True, exist_ok=True)
LOG = open(OUT / "log.txt", "w", encoding="utf-8")
SUB = "MSub1"


def say(t):
    print(t, flush=True)
    LOG.write(str(t) + "\n")
    LOG.flush()


def device_file():
    p = DATA / "device.s2p"
    p.write_text(DEVICE, encoding="utf-8")
    return str(p)


def msub():
    s = LAMINATE
    return {"H": f"{s['h']} mm", "Er": f"{s['er']}", "Mur": "1", "Cond": "5.8E+7",
            "Hu": "1.0e+33 mm", "T": f"{s['t']} mm", "TanD": f"{s['tand']}",
            "Rough": f"{s['rough']} mm"}


THROUGH = ("SeriesL", "SeriesC", "Line", "Device")


def chain(parts, start, end, tag=""):
    """Parts from one place to the other. Coils and capacitors keep their
    quality at every frequency: an equation of an impedance, as ADS lets no
    resistor change with frequency."""
    rows, here, n = [], start, 0
    last = max((i for i, p in enumerate(parts) if p[0] in THROUGH), default=-1)
    if last < 0:
        rows.append(f"R:{tag}Join {start} {end} R=1e-6 Ohm")

    def loss(k, a, b, kind, v, q):
        if kind.endswith("L"):
            z = f"{2 * math.pi * v * 1e-9 / q:.9e}*freq"
        else:
            r = 1 / (2 * math.pi * v * 1e-12)
            r = r / q if kind == "SeriesC" else r * q
            z = f"if freq==0 then 1e12 else {r:.9e}/freq endif"
        rows.append(f"Z_Port:{tag}Q{k} {a} {b} Z[1,1]={z}")

    def line(k, a, b, p):
        if p[3] is None or LAMINATE["strip"]:
            rows.append(f"TLIN:{tag}TL{k} {a} {b} Z={p[1]} Ohm E={p[2]} F={MIDDLE} GHz")
        else:
            rows.append(f'MLIN2:{tag}TL{k} {a} {b} Subst="{SUB}" W={p[3]} mm L={p[5]} mm '
                        "Wall1=1.0E+30 mm Wall2=1.0E+30 mm Mod=1")

    for i, p in enumerate(parts):
        k, kind, to = i + 1, p[0], here
        if kind in THROUGH:
            n += 1
            to = end if i == last else f"{tag}m{n}"
        if last < 0 or i > last:
            here = to = end
        if kind == "SeriesL":
            rows.append(f"L:{tag}L{k} {here} {tag}q{k} L={p[1]} nH")
            loss(k, f"{tag}q{k}", to, *p)
        elif kind == "SeriesC":
            rows.append(f"C:{tag}C{k} {here} {tag}q{k} C={p[1]} pF")
            loss(k, f"{tag}q{k}", to, *p)
        elif kind == "ShuntL":
            rows.append(f"L:{tag}L{k} {here} {tag}q{k} L={p[1]} nH")
            loss(k, f"{tag}q{k}", "0", *p)
        elif kind == "ShuntC":
            rows.append(f"C:{tag}C{k} {here} 0 C={p[1]} pF")
            loss(k, here, "0", *p)
        elif kind == "Line":
            line(k, here, to, p)
        elif kind == "Open":
            line(k, here, f"{tag}e{k}", p)
            rows.append(f"R:{tag}R{k} {tag}e{k} 0 R=1e12 Ohm")
        elif kind == "Short":
            line(k, here, "0", p)
        else:
            rows.append(f'S2P:SNP{k} {here} {to} 0 File="{device_file()}" '
                        'Type="touchstone" InterpMode="linear" InterpDom="" '
                        'ExtrapMode="constant" Temp=27.0 CheckPassivity=0')
        here = to
    return rows


def laminate(rows):
    """The lines' laminate, if any part is a line of copper."""
    if any(r.startswith("MLIN2") for r in rows):
        return [f"model {SUB} MSUB " + " ".join(f"{k}={v}" for k, v in msub().items())]
    return []


def db(v):
    return 20 * math.log10(max(abs(v), 1e-12))
