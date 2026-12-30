"""NAME, an RF circuit from Trace: simulated in Keysight ADS and compared.

It writes ADS_NAME next to this file: the S-parameters and log.txt.
"""
#HEAD#


def netlist():
    a, b, s = SWEEP
    rows = [r.replace("#DATA_DIR#", DATA.as_posix()) for r in ROWS.split("\n") if r.strip()]
    for name, text in FILES.items():
        (DATA / name).write_text(text, encoding="utf-8")
    head = [f'Options ResourceUsage=yes UseNutmegFormat=no EnableOptim=no TopDesignName="{NAME}"']
    head += [f'#uselib "ckt" , "{k}"' for k in sorted({r.split(":")[0] for r in rows if re.match(r"S\d+P:", r)})]
    if LAID:
        head.append(f"model {SUB} MSUB " + " ".join(f"{k}={v}" for k, v in msub().items()))
    tail = [f"SweepPlan: SP1_stim Start={a} GHz Stop={b} GHz Step={s} MHz",
            'S_Param:SP1 CalcS=yes CalcY=no CalcZ=no SweepVar="freq" SweepPlan="SP1_stim"']
    return "\n".join(head + rows + tail) + "\n"


def simulate():
    """GHz and every S, row by row."""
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
    of = {re.sub(r"\s", "", str(c)).upper().replace("(", "[").replace(")", "]"): c for c in t.columns}
    n = range(1, PORTS + 1)
    s = [[complex(v) for v in t[of[f"S[{i},{k}]"]]] for i in n for k in n]
    return [(complex(f).real / 1e9, *row) for f, *row in zip(t["freq"], *s)]


def main():
    got = simulate()
    lines = [f"! {NAME}: from Trace, simulated in ADS", "# GHz S RI R 50"]
    for f, *s in got:
        if PORTS == 2:
            s = [s[0], s[2], s[1], s[3]]
        t = [f"{v.real:.9f} {v.imag:.9f}" for v in s]
        wide = PORTS if PORTS > 2 else len(t)
        rows = [" ".join(t[i + j:min(i + j + 4, i + wide)])
                for i in range(0, len(t), wide) for j in range(0, wide, 4)]
        lines.append(f"{f:.9f} " + "\n".join(rows))
    (OUT / f"{NAME}.s{PORTS}p").write_text("\n".join(lines) + "\n", encoding="utf-8")
    trace = []
    for r in TRACE.split("\n"):
        v = [float(x) for x in r.split()]
        if v:
            trace.append((v[0], [complex(*v[i:i + 2]) for i in range(1, len(v), 2)]))
    far = (0.0, 0.0, 0)
    for f, *s in got:
        t = min(trace, key=lambda t: abs(t[0] - f))[1]
        far = max(far, *((abs(a - b), f, i) for i, (a, b) in enumerate(zip(s, t))))
    say(f"{'GHz':>9}  each S from port 1, dB: ADS / Trace")
    for i in range(9):
        f, *s = got[round(i * (len(got) - 1) / 8)]
        t = min(trace, key=lambda t: abs(t[0] - f))[1]
        say(f"{f:9.4f}  " + "   ".join(f"{db(s[k * PORTS]):7.2f} /{db(t[k * PORTS]):7.2f}" for k in range(PORTS)))
    d, f, i = far
    say(f"Farthest apart: {d:.4f}, S({i // PORTS + 1},{i % PORTS + 1}) at {f:.4f} GHz (S as a number; 0.01 is very close)")
    say(f"Send back: {OUT / 'log.txt'} and {NAME}.s{PORTS}p")


try:
    main()
except Exception:
    say(traceback.format_exc())
    say("It did not work. Send back log.txt.")
finally:
    LOG.close()
