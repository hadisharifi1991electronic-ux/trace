"""NAME, designed in Trace: a load pull and an amplifier, in Keysight ADS.

It writes ADS_NAME next to this file: every load tried, the amplifier driven
harder and harder, how both compare with Trace's, and log.txt.
"""
import zipfile
#HEAD#


def bench(source, load, drive):
    """The device with its supplies between places s and l."""
    return [
        "Options gmin=1.0e-14 TNOM = 25  Imax= 100 Imelt= 100",
        *DEVICE_PARTS.strip().splitlines(),
        "V_Source:SRC1 vc 0 Type=\"V_DC\" Vdc=%r V SaveCurrent=1" % VCC,
        "V_Source:SRC2 vb 0 Type=\"V_DC\" Vdc=%r V SaveCurrent=1" % VBB,
        "Short:Icc vc vc1 Mode=0 SaveCurrent=yes",
        "Short:Ibb vb vb1 Mode=0 SaveCurrent=yes",
        "L:Lc vc1 collector L=1 uH Noise=yes",
        "L:Lb vb1 near L=1 uH Noise=yes",
        f"R:Steady near base R={max(STEADY, 1e-6)!r} Ohm",
        "C:Cb s1 near C=1.0 uF",
        "C:Cc collector l C=1.0 uF",
        "Short:Iin s s1 Mode=0 SaveCurrent=yes",
        *source,
        *load,
        f"Pavs={drive}",
    ]


def output():
    return ['HB:HB1 MaxOrder=4 Freq[1]=RFfreq Order[1]=9 StatusLevel=2 FundOversample=4 Restart=no #SWEEP# '
            'OutputPlan="HB1_Output"',
            'OutputPlan:HB1_Output Type="Output" UseNodeNestLevel=yes NodeNestLevel=2 '
            'UseEquationNestLevel=yes EquationNestLevel=2 UseSavedEquationNestLevel=yes '
            'SavedEquationNestLevel=2 UseDeviceCurrentNestLevel=no DeviceCurrentNestLevel=0 '
            'DeviceCurrentDeviceType="All" DeviceCurrentSymSyntax=yes UseCurrentNestLevel=yes '
            'CurrentNestLevel=999 UseDeviceVoltageNestLevel=no DeviceVoltageNestLevel=0 '
            'DeviceVoltageDeviceType="All"']


def number(z):
    return f"({z.real:.9f}+j*({z.imag:.9f}))"


def options():
    return f'Options ResourceUsage=yes UseNutmegFormat=no EnableOptim=no TopDesignName="{NAME}"'


def pull_netlist(loads):
    """Loads one after another: reflections about 50 ohm at the carrier, 50
    ohm at its harmonics."""
    rows = [options(), f"RFfreq={MIDDLE} GHz", "kload=1",
            "Gammas=list(" + ",".join(number(g) for g in loads) + ")",
            "iharm=int(min(abs(freq)/RFfreq+1.5,3))",
            f"SrcArray=list(50+j*0,{number(SOURCE)},50+j*0)", "Zsource=SrcArray[iharm]",
            "LoadArray=list(0*j,Gammas[kload],0*j)", "Tuner=LoadArray[iharm]"]
    rows += bench(
        ["Port:PORT1 s 0 Num=1 Z=Zsource P[1]=dbmtow(Pavs) Freq[1]=RFfreq Noise=yes"],
        ["Short:Iload l out Mode=0 SaveCurrent=yes", "S_Port:Tune out 0 S[1,1]=Tuner Z[1]=50"],
        DRIVE)
    rows += [r.replace("#SWEEP#", "") for r in output()]
    rows += ['ParamSweep:Sweep1 SimInstanceName[1]="HB1" StatusLevel=2 SweepVar="kload" SweepPlan="Loads"',
             f"SweepPlan: Loads Start=1 Stop={len(loads)} Step=1"]
    return "\n".join(rows) + "\n"


def amplifier_netlist(f):
    """The whole amplifier between 50 ohm, driven harder and harder."""
    ins, outs = chain(INPUT, "p1", "s", "i"), chain(OUTPUT, "l", "p2", "o")
    drives = [r[0] for r in SWEPT[0][1]]
    rows = [options(), f"RFfreq={f} GHz", *laminate(ins + outs)]
    rows += bench(
        ["Port:PORT1 p0 0 Num=1 Z=50 Ohm P[1]=dbmtow(Pavs) Freq[1]=RFfreq Noise=yes",
         "Short:Iport p0 p1 Mode=0 SaveCurrent=yes", *ins],
        [*outs, "Short:Iload p2 out Mode=0 SaveCurrent=yes", "R:Load out 0 R=50 Ohm"],
        drives[0])
    rows += [r.replace("#SWEEP#", 'SweepVar="Pavs" SweepPlan="Drives"') for r in output()]
    rows += [f"SweepPlan: Drives Start={drives[0]} Stop={drives[-1]} Step={drives[1] - drives[0]}"]
    return "\n".join(rows) + "\n"


def run(name, text, var):
    """What ADS finds: for each value of the swept one, places and currents
    at each harmonic."""
    import keysight.ads.dataset as dataset
    from keysight.edatoolbox import ads
    where = os.environ.get("HPEESOF_DIR")
    sim = ads.CircuitSimulator(hpeesof_dir=where) if where else ads.CircuitSimulator()
    log = DATA / f"{name}.log"
    try:
        sim.run_netlist(text, output_dir=str(DATA), working_dir=str(DATA),
                        netlist_file=str(DATA / f"{name}.net"),
                        output_file=str(log), dataset_name=name)
    except Exception:
        if log.exists():
            say(log.read_text(encoding="utf-8", errors="replace")[-3000:])
        raise
    best = None
    with dataset.open(str(DATA / f"{name}.ds")) as d:
        for i, key in enumerate(list(d.varblocks.keys())):
            t = d.varblocks[key].to_dataframe().reset_index()
            t.to_csv(DATA / f"{name}_{i}.csv", index=False)
            low = {re.sub(r"\s", "", str(c)).lower(): c for c in t.columns}
            LOG.write(f"  {name}: {key} has {len(t)} rows of {list(low)}\n")
            if best is None and "freq" in low and any(c.startswith("iload") for c in low):
                best = t, low
    if best is None:
        raise KeyError(f"no harmonic balance results in {name}.ds")
    t, low = best

    def column(n):
        for c in (n.lower(), n.lower() + ".i", n.lower() + ".i1"):
            if c in low:
                return [complex(v) for v in t[low[c]]]
        raise KeyError(f"{n} is not in {list(low)}")

    names = ["s1", "out", "Iload", "Iin", "Icc", "Ibb"] + (["p0", "Iport"] if "p0" in low else [])
    table = {n: column(n) for n in names}
    freq = [abs(complex(v)) for v in t[low["freq"]]]
    if var.lower() in low:
        at = [complex(v).real for v in t[low[var.lower()]]]
    else:
        # Each value's rows start again at 0 Hz.
        n, at = -1, []
        for f in freq:
            n += f < 1
            at.append(n)
    o = {}
    top = min(f for f in freq if f > 1)
    for row, (value, f) in enumerate(zip(at, freq)):
        o.setdefault(round(value, 6), {})[round(f / top)] = {n: c[row] for n, c in table.items()}
    return [o[v] for v in sorted(o)]


def dbm(w):
    return 10 * math.log10(max(w, 1e-30)) + 30


def told(p, drive):
    """Power out, gain, efficiency and current, as Trace counts them."""
    one, dc = p[1], p[0]
    out = 0.5 * (one["out"] * one["Iload"].conjugate()).real
    v, i = ("p0", "Iport") if "p0" in one else ("s1", "Iin")
    given = 0.5 * (one[v] * one[i].conjugate()).real
    icc, ibb = abs(dc["Icc"].real), abs(dc["Ibb"].real)
    pae = 100 * (out - given) / (VCC * icc + VBB * ibb)
    return dbm(out), dbm(out) - drive, pae, icc * 1e3


def save(name, head, rows):
    (OUT / name).write_text("\n".join([head] + [",".join(f"{v:.6f}" for v in r) for r in rows]) + "\n",
                            encoding="utf-8")


def apart(what, pairs):
    for n, i in (("power out", 0), ("efficiency", 2), ("current", 3)):
        d = [a[i] - b[i] for a, b in pairs]
        u = ("dB", "", "%", "mA")[i]
        say(f"  {what}, {n}: at most {max(map(abs, d)):.3f} {u} apart, {sum(map(abs, d)) / len(d):.3f} on the whole")


def load_pull():
    loads = [complex(*r[:2]) for r in LOADS]
    say(f"Load pull: {len(loads)} loads at {MIDDLE:.4f} GHz, {DRIVE} dBm ...")
    try:
        got = run(f"{NAME}_pull", pull_netlist(loads), "kload")
        if len(got) != len(loads):
            raise ValueError(f"{len(got)} answers to {len(loads)} loads")
    except Exception:
        say(traceback.format_exc())
        say("Not all at once: one load after another (this takes some minutes).")
        got = []
        for i, g in enumerate(loads):
            got += run(f"{NAME}_pull{i}", pull_netlist([g]), "kload")[:1]
    rows = [told(p, DRIVE) for p in got]
    save(f"{NAME}_loadpull.csv", "load re,load im,out dBm,gain dB,PAE %,Ic mA,Trace out,Trace gain,Trace PAE,Trace Ic",
         [(*t[:2], *a, *t[2:]) for a, t in zip(rows, LOADS)])
    # What the source could give, by its own volts: a check on its meaning.
    p = got[0][1]
    open_v = p["s1"] + SOURCE * p["Iin"]
    say(f"  the source gives at most {dbm(abs(open_v) ** 2 / 8 / SOURCE.real):.3f} dBm (asked: {DRIVE})")
    for n, i in (("most power", 0), ("most efficiency", 2)):
        a = max(range(len(rows)), key=lambda q: rows[q][i])
        t = max(range(len(rows)), key=lambda q: LOADS[q][2 + i])
        z = [50 * (1 + loads[q]) / (1 - loads[q]) for q in (a, t)]
        say(f"  {n}: ADS {rows[a][i]:.2f} at {z[0]:.1f} ohm, Trace {LOADS[t][2 + i]:.2f} at {z[1]:.1f} ohm")
    apart("loads", [(a, t[2:]) for a, t in zip(rows, LOADS)])


def amplifier():
    for n, (f, trace) in enumerate(SWEPT):
        say(f"The amplifier at {f:.4f} GHz, driven harder and harder ...")
        got = run(f"{NAME}_drive{n}", amplifier_netlist(f), "Pavs")
        rows = [told(p, t[0]) for p, t in zip(got, trace)]
        save(f"{NAME}_drive_{f:.4f}GHz.csv", "drive dBm,out dBm,gain dB,PAE %,Ic mA,Trace out,Trace gain,Trace PAE,Trace Ic",
             [(t[0], *a, *t[1:]) for a, t in zip(rows, trace)])
        say("   drive     out: ADS   Trace   PAE: ADS   Trace")
        for a, t in list(zip(rows, trace))[::4]:
            say(f"  {t[0]:6.1f}  {a[0]:10.2f} {t[1]:7.2f} {a[2]:10.1f} {t[3]:7.1f}")
        apart("all drives", [(a, t[1:]) for a, t in zip(rows, trace)])


def main():
    say(f"Python {sys.version.split()[0]}, ADS in {os.environ.get('HPEESOF_DIR', '(not said)')}")
    for step in (load_pull, amplifier):
        try:
            step()
        except Exception:
            say(traceback.format_exc())
            say("That did not finish; the lines above say why.")
    LOG.flush()
    kept = OUT.parent / f"{NAME}_results.zip"
    with zipfile.ZipFile(kept, "w", zipfile.ZIP_DEFLATED) as z:
        for p in sorted(OUT.rglob("*")):
            if p.is_file() and p.suffix in (".csv", ".txt", ".log", ".net"):
                z.write(p, p.relative_to(OUT.parent))
    print(f"Send this one file: {kept}")


main()
