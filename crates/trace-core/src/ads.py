"""NAME, designed in Trace: simulated and drawn in Keysight ADS.

It writes ADS_NAME next to this file: the S-parameters, how they compare
with Trace's, log.txt, and a workspace with the schematic.
"""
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


def netlist():
    """Parts from port 1 to port 2. Coils and capacitors keep their quality
    at every frequency: an equation of an impedance, as ADS lets no resistor
    change with frequency."""
    rows, here, n = [], "n1", 0
    last = max((i for i, p in enumerate(PARTS) if p[0] in THROUGH), default=-1)
    if last < 0:
        rows.append("R:Join n1 n2 R=1e-6 Ohm")

    def loss(k, a, b, kind, v, q):
        if kind.endswith("L"):
            z = f"{2 * math.pi * v * 1e-9 / q:.9e}*freq"
        else:
            r = 1 / (2 * math.pi * v * 1e-12)
            r = r / q if kind == "SeriesC" else r * q
            z = f"if freq==0 then 1e12 else {r:.9e}/freq endif"
        rows.append(f"Z_Port:Q{k} {a} {b} Z[1,1]={z}")

    def line(k, a, b, p):
        if p[3] is None or LAMINATE["strip"]:
            rows.append(f"TLIN:TL{k} {a} {b} Z={p[1]} Ohm E={p[2]} F={MIDDLE} GHz")
        else:
            rows.append(f'MLIN2:TL{k} {a} {b} Subst="{SUB}" W={p[3]} mm L={p[5]} mm '
                        "Wall1=1.0E+30 mm Wall2=1.0E+30 mm Mod=1")

    for i, p in enumerate(PARTS):
        k, kind, to = i + 1, p[0], here
        if kind in THROUGH:
            n += 1
            to = "n2" if i == last else f"m{n}"
        if last < 0 or i > last:
            here = to = "n2"
        if kind == "SeriesL":
            rows.append(f"L:L{k} {here} q{k} L={p[1]} nH")
            loss(k, f"q{k}", to, *p)
        elif kind == "SeriesC":
            rows.append(f"C:C{k} {here} q{k} C={p[1]} pF")
            loss(k, f"q{k}", to, *p)
        elif kind == "ShuntL":
            rows.append(f"L:L{k} {here} q{k} L={p[1]} nH")
            loss(k, f"q{k}", "0", *p)
        elif kind == "ShuntC":
            rows.append(f"C:C{k} {here} 0 C={p[1]} pF")
            loss(k, here, "0", *p)
        elif kind == "Line":
            line(k, here, to, p)
        elif kind == "Open":
            line(k, here, f"e{k}", p)
            rows.append(f"R:R{k} e{k} 0 R=1e12 Ohm")
        elif kind == "Short":
            line(k, here, "0", p)
        else:
            rows.append(f'S2P:SNP{k} {here} {to} 0 File="{device_file()}" '
                        'Type="touchstone" InterpMode="linear" InterpDom="" '
                        'ExtrapMode="constant" Temp=27.0 CheckPassivity=0')
        here = to
    a, b, s = SWEEP
    head = [f'Options ResourceUsage=yes UseNutmegFormat=no EnableOptim=no TopDesignName="{NAME}"']
    head += [f"Port:Term{i} n{i} 0 Num={i} Z={Z0} Ohm Noise=yes" for i in (1, 2)]
    if DEVICE:
        head.insert(1, '#uselib "ckt" , "S2P"')
    if any(r.startswith("MLIN2") for r in rows):
        head.append(f"model {SUB} MSUB " + " ".join(f"{k}={v}" for k, v in msub().items()))
    tail = [f"SweepPlan: SP1_stim Start={a} GHz Stop={b} GHz Step={s} MHz",
            'S_Param:SP1 CalcS=yes CalcY=no CalcZ=no SweepVar="freq" SweepPlan="SP1_stim"']
    return "\n".join(head + rows + tail) + "\n"


THROUGH = ("SeriesL", "SeriesC", "Line", "Device")


def column(table, i, k):
    for c in table.columns:
        if re.sub(r"\s", "", str(c)).upper() in (f"S[{i},{k}]", f"S({i},{k})"):
            return [complex(v) for v in table[c]]
    raise KeyError(f"S[{i},{k}] is not in {list(table.columns)}")


def simulate():
    """GHz and S11, S21, S12, S22 at each."""
    import keysight.ads.dataset as dataset
    from keysight.edatoolbox import ads
    where = os.environ.get("HPEESOF_DIR")
    sim = ads.CircuitSimulator(hpeesof_dir=where) if where else ads.CircuitSimulator()
    log = DATA / "simulator.log"
    try:
        sim.run_netlist(netlist(), output_dir=str(DATA), working_dir=str(DATA),
                        netlist_file=str(DATA / f"{NAME}.net"),
                        output_file=str(log), dataset_name=NAME)
        with dataset.open(str(DATA / f"{NAME}.ds")) as d:
            keys = list(d.varblocks.keys())
            key = next((k for k in keys if str(k).upper().endswith(".SP")), keys[0])
            t = d.varblocks[key].to_dataframe().reset_index()
    except Exception:
        if log.exists():
            say(log.read_text(encoding="utf-8", errors="replace")[-3000:])
        raise
    s = [column(t, *p) for p in ((1, 1), (2, 1), (1, 2), (2, 2))]
    return [(complex(f).real / 1e9, *row) for f, *row in zip(t["freq"], *s)]


def between(table, f):
    """A row of the table at f, straight between its neighbours."""
    k = next((k for k in range(1, len(table) - 1) if table[k][0] >= f), len(table) - 1)
    a, b = table[k - 1], table[k]
    t = (f - a[0]) / (b[0] - a[0])
    return [x + (y - x) * t for x, y in zip(a[1:], b[1:])]


def db(v):
    return 20 * math.log10(max(abs(v), 1e-12))


def joined(s, ends):
    """What comes back and what gets through between the design's own ends."""
    s11, s21, s12, s22 = s
    zs, zl = ends
    gs, gl = ((z - Z0) / (z + Z0) for z in (zs, zl))
    g = s11 + s12 * s21 * gl / (1 - s22 * gl)
    z = Z0 * (1 + g) / (1 - g)
    back = (z - zs.conjugate()) / (z + zs)
    t = (abs(s21) ** 2 * (1 - abs(gs) ** 2) * (1 - abs(gl) ** 2)
         / abs((1 - s11 * gs) * (1 - s22 * gl) - s12 * s21 * gs * gl) ** 2)
    return db(back), 10 * math.log10(max(t, 1e-20))


def compare(got):
    lines = [f"! {NAME}: designed in Trace, simulated in ADS", f"# GHz S RI R {Z0}"]
    for f, *s in got:
        lines.append(f"{f:.6f} " + " ".join(f"{v.real:.9f} {v.imag:.9f}" for v in s))
    (OUT / f"{NAME}.s2p").write_text("\n".join(lines) + "\n", encoding="utf-8")
    trace = [(r[0], *(complex(*r[i:i + 2]) for i in (1, 3, 5, 7))) for r in TRACE]
    ends = [(r[0], complex(*r[9:11]), complex(*r[11:13])) for r in TRACE]
    say(f"{'GHz':>9} {'S11: ADS':>9} {'Trace':>7} {'S21: ADS':>9} {'Trace':>7} {'S22: ADS':>9} {'Trace':>7}   (dB, about {Z0} ohm)")
    for i in range(9):
        f, *s = got[round(i * (len(got) - 1) / 8)]
        t = between(trace, f)
        say(f"{f:9.4f} " + " ".join(f"{db(s[k]):9.2f} {db(t[k]):7.2f}" for k in (0, 1, 3)))
    far = max(abs(a - b) / max(1, abs(b)) for f, *s in got for a, b in zip(s, between(trace, f)))
    say(f"Farthest apart anywhere: {far:.4f} (S as a number, of its size where above 1; 0.01 is very close)")
    a, b = BAND
    in_band = [(f, s) for f, *s in got if a * 0.9999 <= f <= b * 1.0001] or [
        min(((f, s) for f, *s in got), key=lambda r: abs(r[0] - a))]
    for who, table in (("ADS", None), ("Trace", trace)):
        r = [joined(between(table, f) if table else s, between(ends, f)) for f, s in in_band]
        say(f"{who:>6}, {a} to {b} GHz between the design's own source and load: "
            f"at most {max(x[0] for x in r):.2f} dB back, at least {min(x[1] for x in r):.2f} dB through")


def draw():
    """The schematic, to look at and change in ADS. Its coils' and capacitors'
    resistors are plain ones, right at the band's middle."""
    import keysight.ads.de as de
    from keysight.ads.de import db_uu
    where = OUT / f"{NAME}_{time.strftime('%Y%m%d_%H%M%S')}_wrk"
    ws = de.create_workspace(str(where))
    ws.open()
    lib = f"{NAME}_lib"
    de.create_new_library(lib, str(where / lib))
    ws.add_library(lib, str(where / lib), de.LibraryMode.NON_SHARED)
    d = db_uu.create_schematic(f"{lib}:{NAME}:schematic")
    move = de.db.Transaction(d, NAME)

    def put(of, what, x, y, angle, name=None, **values):
        more = {"name": name} if name else {}
        i = d.add_instance((of, what, "symbol"), (x, y), angle=angle, **more)
        for k, v in values.items():
            i.parameters[k].value = v

    def ground(x, y):
        put("ads_rflib", "GROUND", x, y, -90)

    def term(x, n):
        put("ads_simulation", "Term", x, 0.0, -90, f"Term{n}", Num=str(n), Z=f"{Z0} Ohm")
        ground(x, -1.0)

    r, t = "ads_rflib", "ads_tlines"
    w = 2 * math.pi * MIDDLE
    term(0.0, 1)
    x, wires = 0.0, []

    def go(to):
        nonlocal x
        wires.append([(x, 0.0), (to, 0.0)])
        x = to

    micro = not LAMINATE["strip"]
    for i, p in enumerate(PARTS):
        k, kind = i + 1, p[0]
        go(x + 1.5)
        if kind in ("SeriesL", "ShuntL"):
            e = {"L": f"{p[1]} nH"}
            ohm = w * p[1] / p[2]
        elif kind in ("SeriesC", "ShuntC"):
            e = {"C": f"{p[1]} pF"}
            ohm = 1e3 / (w * p[1]) * (p[2] if kind == "ShuntC" else 1 / p[2])
        if kind in ("SeriesL", "SeriesC"):
            put(r, kind[-1], x, 0.0, 0, f"{kind[-1]}{k}", **e)
            x += 1.0
            go(x + 0.25)
            put(r, "R", x, 0.0, 0, f"R{k}", R=f"{ohm:.4f} Ohm")
            x += 1.0
        elif kind == "ShuntL":
            put(r, "L", x, 0.0, -90, f"L{k}", **e)
            put(r, "R", x, -1.0, -90, f"R{k}", R=f"{ohm:.4f} Ohm")
            ground(x, -2.0)
        elif kind == "ShuntC":
            put(r, "C", x, 0.0, -90, f"C{k}", **e)
            ground(x, -1.0)
            go(x + 1.0)
            put(r, "R", x, 0.0, -90, f"R{k}", R=f"{ohm:.1f} Ohm")
            ground(x, -1.0)
        elif kind == "Device":
            try:
                s2p = d.add_instance(("ads_datacmps", "S2P", "symbol"), (x, 0.0), angle=0, name=f"SNP{k}")
                s2p.parameters["File"].value = f'"{device_file()}"'
            except Exception as e:
                say(f"  the transistor could not be drawn ({e}): set an S2P part to {device_file()} there")
            x += 1.0
        else:
            across = kind != "Line"
            angle = -90 if across else 0
            if micro and p[3] is not None:
                cell, long = ("MLEF", p[4]) if kind == "Open" else ("MLIN", p[4])
                put(t, cell, x, 0.0, angle, f"TL{k}", Subst=f'"{SUB}"', W=f"{p[3]} mm", L=f"{long} mm")
            else:
                put(t, "TLIN", x, 0.0, angle, f"TL{k}", Z=f"{p[1]} Ohm", E=f"{p[2]}", F=f"{MIDDLE} GHz")
            if kind == "Short":
                ground(x, -1.0)
            if not across:
                x += 1.0
    go(x + 1.5)
    term(x, 2)
    a, b, s = SWEEP
    put("ads_simulation", "S_Param", 0.0, 2.2, 0, "SP1", Start=f"{a} GHz", Stop=f"{b} GHz", Step=f"{s} MHz")
    if micro and any(p[0] in ("Line", "Open", "Short") for p in PARTS):
        put(t, "MSUB", 4.0, 2.2, 0, SUB, **msub())
    for v in wires:
        d.add_wire(v)
    move.commit()
    d.save_design()
    (DATA / f"{NAME}_drawn.net").write_text(d.generate_netlist(), encoding="utf-8")
    de.close_workspace()
    return where


def main():
    say(f"Python {sys.version.split()[0]}, ADS in {os.environ.get('HPEESOF_DIR', '(not said)')}")
    say(f"Simulating {NAME} ...")
    try:
        compare(simulate())
    except Exception:
        say(traceback.format_exc())
        say(f"The simulation did not finish. {OUT / 'log.txt'} says why.")
    say("Drawing the schematic ...")
    try:
        say(f"  open this workspace in ADS: {draw()}")
    except Exception:
        say(traceback.format_exc())
        say("The schematic could not be drawn; the results above do not need it.")
    say(f"Everything is in {OUT}")


main()
