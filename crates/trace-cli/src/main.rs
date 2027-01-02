//! `trace`: the command-line front end (also run by `trace-app.exe`
//! when it is given a command).

mod amp;
mod cavity;
mod channel;
mod circuit;
mod coupler;
mod divider;
mod filter;
mod horn;
mod lpda;
mod matching;
mod mux;
mod muxmetal;
mod pull;
mod sma;
mod viadesign;
mod view;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use trace_core::{Board, LayerKind, Length, Sheet};

const USAGE: &str = "\
trace: read Altium, Allegro and Gerber designs with the Trace engine

Boards can be Altium .PcbDoc, KiCad .kicad_pcb, Cadence Allegro .brd (16.0 or newer), Trace
.tracepcb, or Gerber and drill files: a folder, a .zip, or one file.
Any command takes --stackup <file> to put a stack-up file (see trace stackup)
on the board, for boards whose file has none.

USAGE:
    trace inspect <board|file.SchDoc>           Summary of a board or sheet
    trace pairs <board> [max-skew]              Differential pair lengths and skew (default max-skew 5mil)
    trace optimize antenna KIND f=GHZ band=LO:HI vary=KEY:LO:HI[:STEP],... [method=bo|nm|cmaes|ga|pso|pattern]
                    [budget=N] [two=1] [maxdof=N] [KEY=mm ...]
                                                Optimise an antenna's dimensions with the 3D FEM: the worst return
                                                loss over the band (plus a fifth of its mean), two=1 rewarding two
                                                resonances; Bayesian (GP, UCB) by default
    trace optimize launch band=LO:HI [goal=DB] [steps=N] [vary=KEY[:LO:HI[:STEP]],...]
                    [method=...] [budget=N] [maxdof=N] [KEY=mm ...]
                                                Match an edge-mount SMA to a grounded coplanar line: steps of width
                                                and gap under and past its pin (w1 g1 l1 from the board's edge, w2 ...),
                                                the connector's flange, PTFE, pin and legs in the 3D FEM. Same board
                                                without the search: trace fem edge_launch f=GHZ [KEY=mm ...]
    trace optimize sma samtec|amphenol [band=LO:HI] [goal=DB] [KEY=mm ...] [hfss=] [board=]
                                                Match a right-angle SMA standing on a four-layer board (Samtec
                                                SMA-J-P-x-RA-SM1 or Amphenol 132225): the openings round its pad
                                                in every layer and the line's first stretch, connector included
    trace optimize pad <board> REF.PAD band=LO:HI [goal=DB] [vary=KEY[:LO:HI[:STEP]],...]
                    [try=KEY:V,...] [method=...] [budget=N] [maxdof=N] [order=1|2] [out=board]
                                                Optimise a connector's signal pad on the board with the 3D FEM, to
                                                S11 at or below goal (-20 dB) over the band (GHz). Keys, mil: w and l
                                                (the pad across and along its line), void (ground cut-out past the
                                                pad's edges), depth (copper layers it goes through), via (pad edge to
                                                the nearest ground vias). try= solves one design beside the board as
                                                drawn; out= saves the board with the best one. The connector is a
                                                50 ohm port from the pad to the ground beside it, not its real shape
    trace divider <splitter|balun|isolated-balun> [key=value ...]
                                                Wideband splitter, combiner or balun: sizes, response, 3D check,
                                                board and HFSS script; without keys after the kind: 2 to 6 GHz
    trace mux [bands=0/1.9,2.4/4 order=5,5 key=value ...]
    trace lpda [lo= hi= tau= sigma= key=value ...]
    trace muxmetal dir=DIR [rounds=] [solve=]   a multiplexer in metal channels
    trace horn [lo= hi= side= long= key=value ...]
                                                Log-periodic antenna on a board: sizes, match and gain over the
                                                band, board and HFSS script; solve=N checks it in 3D
    trace coupler [lo= hi= couple= key=value ...]
                                                Directional coupler over a very wide band (1 to 18 GHz), forward
                                                and reverse; solve=N checks it in 3D, rounds=N corrects the gaps
    trace hybrid <branch-line|ring|wide-90|wide-180> [lo= hi= key=value ...]
                                                90 and 180 degree hybrids, narrow and wide; solve=N
                                                checks them in 3D, rounds=N corrects the sizes
    trace reflectionless [f0= band= key=value ...]
                                                Band-pass that keeps what it rejects; solve=N solves the copper
                                                in 3D and fits the parts to it. (trace coupler help: all keys)
    trace circuit [FILE.tracerf key=value ...]
                                                An RF circuit of any shape: S at every port, tuned to
                                                goals, how many made keep them, an ADS check
    trace channel FILE.s2p|.s4p [gbps= pam4=yes eq=best svg= tdr=]
                                                the eye and the TDR of a part known by its
                                                S-parameters
    trace matching [lo= hi= load= key=value ...]
                                                Matching networks for a load over a band
    trace amp <DEVICE.s2p> [lo= hi= key=value ...]
                                                Stability, gain and noise of a transistor, the resistor
                                                that steadies it, and an amplifier round it
    trace viadesign <FILE|LAYERSxMIL> <FROM> <TO> [pair= ghz= iso= key=value ...]
                                                the antipad, ground vias and pitch of a via or pair
                                                for least reflection, and how near the next may stand
    trace pull <MODEL> [lo= hi= vcc= ic= drive= key=value ...]
                                                Load pull of a transistor's model (ADS .net, SPICE), the
                                                amplifier made from it, driven into compression
    trace filter <edge|hairpin|interdigital|combline|stepped|stubs|cavity-combline|cavity-interdigital|
                    waveguide|helical|crystal|lc-low|lc-high|lc-band|lc-stop> [lo= hi=] [order=] [key=value ...]
                                                Designs a filter: dimensions and response; csv=, s2p=, cir=, board=,
                                                hfss=out.py; solve=N checks it in 3D, rounds=N corrects it from there
    trace fem antenna <patch_inset|patch_probe|patch_proximity|patch_proximity_2x2|stacked_patch|dipole|monopole|pifa|slot|vivaldi>
                    f=GHZ [key=value ...]
                                                A parametric antenna: starting dimensions for f from the textbook
                                                formulas (patch_inset on er tand h, FR4 1.6 mm by default), any
                                                dimension in mm by name; tune=N moves the resonant size until the
                                                S11 dip sits on f (up to N solves), moving the feed (probe, inset,
                                                slot offset, PIFA feed) for 50 ohm; PML walls unless pml= or shrink=
                                                is given; then the 3D FEM keys below
                                                (farfield=, pml=, hfss=, openems=...); with farfield=, array=NXxNY
                                                [dx= dy= mm] [steer=THETA:PHI] [taper=uniform|cos|cos2] gives the
                                                pattern of a planar array of the element
    trace fem <waveguide|microstrip|stripline|cpw|cpwg|crossover|sma_top|sma_via|pin_field|backplane|breakout> [key=value ...] [-o out.s2p]
                                                3D FEM (HFSS-style): adaptive tetrahedral mesh to dS, wave ports,
                                                S-parameter sweep. Keys: w h len (mil), er tand, a b (mm, waveguide;
                                                len in mm too), g (cpw/cpwg gap, mil), s (pair spacing, mil: odd mode,
                                                Z0 differential), f (adapt GHz), sweep=lo:hi:n, ds, passes, zref (0 = port Z0;
                                                default 50, the waveguide its own TE10 impedance),
                                                maxdof (unknowns cap), order=1|2 (element order; 1: finer mesh per unknown)
                                                board=out.tracepcb|out.PcbDoc: patch_proximity_2x2 as a board,
                                                with cut=MM its upper boards end short of the connector
                                                hfss=out.py: write the model as an HFSS IronPython script instead
                                                openems=out.py: write it as an openEMS (FDTD) Python script instead
                                                farfield=out.csv: the far field (gain, directivity, efficiency,
                                                polarisation, beamwidths; HFSS's CSV layout); ff_step (deg, 2),
                                                ff_f (GHz), ff_kind=gain|realized|dir|rhcp|lhcp, ff_ref=hfss.csv,
                                                ff_html=out.html (3D pattern round the model, polar cuts),
                                                ff_svg=out.svg (phi 0/90 polar cuts)
                                                crossover: an X2AS-class SMT RF/DC crossover (5.08 mm, DC-6 GHz) on a
                                                50 ohm microstrip test board, graded against the X2AS limits. Keys in
                                                mm: body thick z_gnd z_strip w_strip w_end taper r_cast clear pcb_h
                                                w_feed feed w_dc margin air; er tand pcb_er pcb_tand; rough (um, -1
                                                lossless); dc_ports=1 (drive the DC line: isolation); ref=meas.s2p
                                                (compare with a measured RF path)
                                                pin_field pitch=1.27: SEAM with SEAF (FMC+). from=FILE.sNp
                                                seam=BOARD:PART:P,N seaf=BOARD:PART:P,N: a solution of it with
                                                the boards' own vias joined on (eye=Gb/s too); breakout
                                                on=BOARD:PART:P,N [upto=LAYER]: those vias alone in 3D, whose
                                                .s4p (or HFSS's) seam3d= and seaf3d= then take; html=
                                                the connector on both boards in 3D
    trace hfss <board> <x0,y0,x1,y1 | via:NET[,HALF]> <out.py> [cutout options]
                                                The cut-out `trace cutout` solves, as an HFSS IronPython script
                                                (Tools > Run Script): materials, copper, wave and lumped ports, setup
    trace bench <dir> [case...] [--no-solve] [--maxdof 300000] [--order 1|2]
                                                3D FEM benchmarks (msline, stub, iris, via, crossover): each as an
                                                HFSS script that solves and exports by itself, and Trace's own .sNp
    trace sparam compare <a.sNp> <b.sNp> [--all]
                                                Two S-parameter files side by side (ports 1-2): return loss,
                                                insertion loss, S21 phase, a notch's frequency; AGREE or DIFFER
    trace rules <board>                         Design rules by category and kind, in priority order
    trace rules <board> --net <net>             The rule of each kind that applies to a net
    trace rules <board> --check                 Rule problems and scope terms Trace does not judge
    trace rules <board> --params                Every rule with all its parameters
    trace rules <board> --add <Kind> <scope> [KEY=VALUE]... -o <out.PcbDoc>
                                                Adds a rule (ahead of the rules for all nets)
    trace rules <board> --defaults -o <out.PcbDoc>  Default rules for a board that has none
    trace check <board>                         Check length, match, skew and via limits from the board's rules
    trace drc <board> [--all]                   Design rule check: clearance, shorts, width, unrouted nets,
                                                holes, annular rings, mask slivers, silk on pads, silk to silk,
                                                part clearance, board edge, return paths over plane voids
                                                and splits, crosstalk between parallel tracks (also broadside)
    trace returns <board> [net]                 Where return currents leave their track: the nets with the longest
                                                detours at gaps and layer changes, or every one of a net
    trace returns <board> --fix <out>           Puts in the ground vias that bring them back, checked for clearance
    trace impedance <board> [--field]           Stack-up, widths for 50/100 ohm, and the impedance of each pair;
                                                with --field, nets from the field solver, pour beside tracks
                                                counted as coplanar ground
    trace fields <map.tracefield> [out.gif|out.png] [--plane N] [--quantity E|H|energy|current] [--range 30]
              [--phases 0,45,90,135] [--hfss ZIP|FOLDER]
                                                Fields a 3D solve kept (trace fem ... fields=map.tracefield
                                                [fields_hfss=ZIP|FOLDER]) on cut planes, through the cycle, and
                                                how closely they agree with HFSS's
    trace field <board>                         2D field solver on each layer: widths for 50 ohm and 100 ohm
                                                pairs, delay and loss, beside the formulas' answers
    trace field <board> <layer> <w> [s] [--ground G] [out.svg]
                                                Solve one cross-section (a track, or a pair with gap s; mil,
                                                or mm with an mm suffix; --ground: copper G beside it on its layer):
                                                impedance, modes, coupling, RLGC and loss; with out, draw the field
    trace panel <board> <cols>x<rows> <out.tracepcb> [--gap 2mm] [--rail 5mm] [--tabs N] [--vscore]
                                                Panel of copies with rails, fiducials, tooling holes, and
                                                tabs with mouse bites (or V-score lines); then fab or odb it
    trace pindelay <board> <part> [delays.csv out.tracepcb [columns]]
                                                How long a signal takes inside a part to each pin, ps: shown, or
                                                set from a file of pins and ps (`trace fem backplane delays=FILE`
                                                writes a connector's; columns: every other column is
                                                alike); it counts in the nets' lengths
    trace match <board> <net|pair,...> [out.tracepcb] [--target L] [--amp L] [--space L]
                [--style accordion|trombone|sawtooth] [--bend miter|arc] [--miter-angle 45]
                [--bend-size 50%] [--skew]
                                                Match the nets' lengths (to the longest, or the target) with
                                                meanders where they fit; with out, save the board tuned. A
                                                differential pair (named, or both nets given) is tuned as a pair:
                                                both legs meander together and its mean length is matched.
                                                --skew: phase tune each pair's skew instead, with small bumps on its
                                                shorter leg away from the partner (height 3 track widths by default).
                                                Bends are never square: mitered at --miter-angle to the track
                                                (default 45) or arcs, --bend-size of the room at each bend (50%)
    trace sim <board> <U1.pin> <U2.pin> --ibis drv.ibs [--rx-ibis rx.ibs] [--model M] [--rx-model M]
              [--rate 1G] [--bits N] [--corner typ|min|max] [--term 50|50@0.9|100diff] [--single]
              [--df 0.02] [--rough 1um] [--lossless] [--no-xtalk] [--formulas] [out.svg]
                                                Simulate the route from a driver pin to a receiver pin with IBIS
                                                models (a pair when the net has a partner): waveforms and eye,
                                                with track loss and crosstalk from nets beside the route
    trace pdn <board> <net> [--ground GND] [--volts 1.0] [--ripple 3] [--amps 2] [--target 10m] [--band 100M]
              [--fmin 100k] [--fmax 1G] [--points 120] [--vrm U5] [--loads U1,U2] [--cell 50]
              [--die-c 20n] [--die-r 5m] [--pkg-l 50p] [--add 4]
              [--optimise] [--no-assume] [--csv out.csv] [out.svg]
                                                PDN impedance of a supply's plane pair against frequency at
                                                each load, with its capacitors and regulator; target check;
                                                --optimise picks capacitor values and drops spare ones
                                                --die-c: the chip's capacitance inside its package (seen through
                                                --pkg-l), so the curves are what the die sees; --add N: N empty
                                                sites round each load the optimiser may fill; out.svg: the chart
    trace ir <board> <net> [--source U5] [--volts 1.0] [--load U1=5A ...] [--total 10A] [--plating 0.8mil] [out.svg]
                                                DC voltage drop (IR drop) over a supply net's pours, tracks and
                                                vias from the source part to the loads (no --load: the total,
                                                default 1 A, shared by pad count); with out, a drop map per layer
    trace path <board> <from> [<to>] [--ghz 6] [--points 200] [--quick-vias] [--model PATTERN=file.sNp]
               [--load chip.s1p] [--df 0.02] [--fmin GHz] [--fit PATTERN] [--tune [1-6] [--il-weight 1]
               [--any] [--free PATTERN]] [--eye GBPS [--amp 0.8] [--rise PS] [--prbs 7] [--eye-svg eye.svg]
               [--ffe PRE,POST] [--ctle DB[@GHZ]] [--dfe N[@LIMIT]] [--ami FILE.ami|.ibs] [--eq auto|ffe|ctle] [--xtalk]]
               [out.s2p] [out.svg] [out.csv]
                                                whole-path loss: the routed path from a pin (J503.1, or a part
                                                with one signal pin, or a net) to another (default: the farthest
                                                chip pin), through series parts and baluns, with shunt parts off
                                                it; traces from the field solver, vias in 3D (--quick-vias: a
                                                coaxial estimate), parts from --model files (by designator,
                                                value or part number; .s2p, .s1p shunt, .s3p balun with port 1
                                                unbalanced) or from their value and case. Cascaded insertion and
                                                return loss to --ghz (worst RL from --fmin); --load ends it in
                                                a chip's port model. Parts valued TBD/DNI/DNP (or not fitted in
                                                the variant) are left out; parts on the same two nets combine,
                                                and of footprints stacked on the same pads one is taken (--fit).
                                                --tune: chooses E12 capacitors and inductors for the empty (TBD,
                                                DNI, or --free) sites for the best worst-case return loss (into
                                                --load) over the band, plus --il-weight x mean insertion loss;
                                                --any lets C and L sites take either.
                                                --eye: PRBS eye at the far end (into --load) from the path's
                                                pulse response: height, width, jitter, worst case from the
                                                cursors; --amp volts p-p into a matched load, --rise 20-80 %
                                                ps (default 0.3 bit); sweeps to 2.5 x the bit rate by default.
                                                --ffe: transmit pre and post taps; --ctle: receiver peaking, dB
                                                at GHz (default half the bit rate); --eq picks them for the
                                                widest worst case eye. --xtalk: nets beside the path's traces
                                                switch too (near or far end, whichever is worse), in the eye and
                                                as each one's worst case closure.
    trace rf <board> [--band 0.5-6] [--points 200] [--quick-vias] [--model PATTERN=file.sNp]
             [--load PATTERN=chip.s1p]... [--rl 10] [--il-budget DB] [--only J3*] [--from PIN]...
             [--fit PATTERN] [--df 0.02] [--out DIR] [report.txt] [report.csv] [report.svg]
                                                whole-board RF report: every coaxial connector's signal pin (SMA,
                                                U.FL, MMCX..., or a connector with one signal pin among ground
                                                pins) followed through series parts and baluns to the farthest
                                                chip pin, as trace path does, each kind of via solved in 3D once.
                                                Paths named and sorted by their nets (RX, ORX, TX, LO, clock);
                                                IL at points in the band, worst RL from its bottom (into a chip
                                                model where --load PATTERN matches the end pin, its net, the
                                                path or its class), the sections that reflect and lose most.
                                                --rl: return loss goal; --il-budget: IL limit at the top.
                                                --out DIR: report, CSV, chart, and each path's .s2p and .svg.
                                                Exits 1 when a path needs a look
    trace lc <value> [--case 0402] [--family LQW15AN] [--band 0.1-6] [--points 13] | trace lc --list
                                                chip L/C parasitics library (used by trace path, trace rf and
                                                --tune): SRF, Q, ESR/ESL and the impedance over the band of a
                                                0201/0402/0603/0805 capacitor (pF/nF/uF value) or inductor (nH),
                                                by family (Murata GJM/GRM/GQM, LQW/LQG/LQP, Coilcraft 0201HL/
                                                0402HP/0402DC/0603HP; a part number picks it) or generic by case.
                                                Typical datasheet values; a vendor .s2p (--model) wins
    trace bom <board> [--boards N] [--parts parts.csv]... [--mouser KEY] [--refresh] [--no-cache]
              [--template parts.csv] [bom.csv|report.txt]
                                                BOM with part data: lines by part number, value and footprint
                                                (variant and DNP parts left off), joined with each part
                                                number's lifecycle, stock, price breaks and datasheet from
                                                parts files (CSV: MPN, Manufacturer, Lifecycle, Stock,
                                                Price@1, Price@100 ...), the cache of earlier lookups, or the
                                                Mouser Search API (--mouser KEY or MOUSER_API_KEY; free key
                                                from mouser.com/api-hub). Flags obsolete, end of life and NRND
                                                parts, too little stock for N boards, no part number, a part
                                                number on two footprints, lines that could share a part, one
                                                source; costs per board and for N. --template writes a parts
                                                file to fill in. Exits 1 on errors.
    trace thermal <board> --power U1=2.5W[@jc0.5/jb8]... [--heatsink U1=40x40x20[,fins=10,fin=1,base=3,
                  k=200,tim=0.1@3,contact=0.05]] [--ambient 25] [--air M/S] [--vertical] [--cell MM]
                  [--k-diel 0.81/0.29] [--check] [--maps t,flux,gradient,power,air] [--planes all]
                  [--at X,Y] [--decades 3] [--sweep depth|x|y] [map.svg] [maps.gif] [temps.csv] [report.txt]
                                                3D steady-state temperatures: board conduction from the real copper
                                                of every layer and the via barrels, parts as JEDEC two-resistor
                                                packages (θJC, θJB; guessed from package kind and size when not given), plate-fin
                                                heatsinks with TIM and contact resistance, natural or forced
                                                convection from correlations and radiation; Tj per part, maps per
                                                layer, heat balance; --check solves again on a 1.5x finer grid and
                                                gives error bars. map.svg: density maps of temperature, heat flux
                                                |k grad T|, gradient, power density put in and heat to air on every
                                                copper layer, mid-dielectric and side views through the hottest
                                                point (--at X,Y mm; --planes all for every slab; --maps picks);
                                                maps.gif sweeps the cut down the layers (--sweep x|y: side views)
                  [--ir NET=AMPS[@SOURCE][:VOLTS]]... [--no-couple]
                                                coupled with the DC IR drop: each rail's copper loss (I²R in its
                                                planes, tracks and vias) heats the board where it is lost, and the
                                                hotter copper's resistivity (+0.393 %/K) feeds back into the drop
                                                until the hottest point settles; loads shared by pad count, source
                                                guessed and volts read from the net name unless given
    trace bus <board> NETS... --from U1 [--to U5] --rate MT/S [--strobe DQS0] [--swing 0.8] [--rise PS]
              [--setup PS] [--hold PS] [--mask 136mV,0.2UI] [--offset 0.5 | --edge-aligned] [--no-xtalk]
              [--vias-3d] [--prbs 7] [timing.svg] [bits.csv] [report.txt]
                                                parallel bus (DDR byte lane, address bus, any source-synchronous
                                                group; NETS are names or patterns such as DDR_DQ*): every bit's
                                                routed path cascaded from the board, its eye with the nets beside
                                                it switching, its valid window against the strobe's edge (flight
                                                time, launch offset, jitter), setup/hold margins per bit, the
                                                receiver mask at the strobe (DDR4-2400: 136mV,0.2UI), and the
                                                bus's margin as routed, trained and per-bit deskewed. Exits 1 on
                                                a failure
    trace emi <board> [--net CLK=25MHz@2ns,3.3V]... [--no-auto] [--clock 50MHz@1ns,3.3V] [--signal ..] [--ibis ..]
              [--cable J1=1m] [--rail VCC=1A@100MHz] [--map near.svg] [--quick]
              [--limit cispr-b|cispr-a|fcc-b|fcc-a] [--margin 6] [spectrum.svg] [findings.csv] [report.txt]
                                                board-level EMI check of the fast nets (clocks found by name,
                                                the nets given, every pair): tracks over plane gaps or splits,
                                                layer changes with no return via or capacitor near, fast tracks
                                                near the board edge, ground stitching along the edge over
                                                lambda/20, and each clock's radiation (differential-mode loop,
                                                Ott) against the FCC or CISPR 32 limit; then the EMI simulation:
                                                every net and pair as a source (IBIS --ibis U1=f.ibs, given
                                                --signal NET=12Gbps@30ps,0.8V | 125MHz | 2.4GHz,0dBm, or a whole
                                                kind: class:rf|lo|serdes|lvds|clock|cmos=..., else a
                                                default for its kind), radiated by its outer traces (loops with
                                                the wave's phase, worst direction), by the cables on the
                                                connectors (common mode, --cable J1=2m), by the power planes'
                                                cavity edges (PDN model with the caps; --rail VCC=1A@100MHz) and
                                                the decoupling loops: spectrum against the limit with each
                                                source's share (spectrum.svg), the fixes and what each gains, and
                                                --map near.svg: |H| over the board and current density per layer
                                                at the worst frequency. --quick: the layout check only;
                                                --no-cmos, --no-planes. Exits 1 on a high finding or a failure
    trace flex <board> [--radius [B1=]MIL] [--dynamic] [--keepout 30] [--angle 10] [report.txt]
                                                rigid-flex: zones with their layers and thickness, bends with
                                                their least radius (IPC-2223: 6/12/24x the flex, 100x dynamic),
                                                and the flex checks: vias and parts in flex or near its edge,
                                                tracks off square across a bend or turning in it, copper on
                                                layers a zone lacks, stacked tracks or pours in a bend
    trace compare <first> <second> [--tol 1] [--length-tol 10] [--no-routing] [report.txt|report.csv]
                                                design compare: parts added, removed, moved, rotated, flipped or
                                                changed (footprint, value, part number), nets added, removed,
                                                renamed (same pins) or with pins joined or left, routing per
                                                net (length, vias, layers), net classes, pairs, rules and the
                                                stack-up; exits 1 when they differ
    trace zcheck <board> [--tol 10] [--rule PATTERN=Z] [--diff PATTERN=Z] [--no-pairs] [--no-rf]
                 [--no-vias] [--via-kinds N] [--min-length 30] [--ghz 6] [--no-name-pairs] [report.csv]
                                                board-wide impedance check: every controlled trace run (field
                                                solver, per net, layer and width) and every kind of via, single
                                                or a pair's (--via-kinds N: the N worst also in 3D, minutes each)
                                                against its target, with the antipad that brings it there. Targets: --rule/--diff (net or pair name,
                                                * and ?), every pair (100, USB 90, PCIe/SATA 85) and nets on
                                                coax connector pins (50). Off by more than --tol % fails.
    trace via <board> <layer> <layer> [--drill D] [--pad P] [--antipad A] [--width W] [--width2 W]
              [--pair PITCH] [--oval] [--returns N@D] [--backdrill] [--fmax 40] [--cell C]
              [--target 50] [--fab drill=8-20,ring=4,antipad=20-80,gap=4]
              [--er 3.6] [--df 0.004] [--lossless] [--rough 1.0] [--feed 1in]
              [--optimise GHz [--free-pitch] [--try-backdrill] [--keep-pad]] [--check] [out.s2p] [out.svg]
                                                3D full-wave (FDTD) solve of a via from one layer to another
                                                with the board's stack-up (default drill, pad and antipad from
                                                its commonest via): S11/S21, or Sdd for a pair, as Touchstone
                                                and a plot; the stub resonance when the barrel runs on.
                                                --optimise GHz sweeps the antipad (--oval for a pair) and the
                                                return vias for the best return loss to GHz, keeping the pair's
                                                pitch unless --free-pitch; it also tries smaller pads (unless
                                                --keep-pad) and, with --try-backdrill, removing the stub.
                                                --check solves again on a finer grid and says if it converged;
                                                --accurate [dB] refines the grid until |S21| moves less than dB
                                                (0.05), extrapolates to a zero cell size and gives error bars;
                                                every solve ends with a passivity and causality check;
                                                round metal is conformal (--staircase for the old stepped grid);
                                                --target Z sizes the antipad (then the drill) for that via
                                                impedance within the --fab limits; with --fab, --optimise also
                                                tries drills in range and counts the through loss.
                                                --target and --optimise judge by the accurate (converged) solve
                                                by default, the quick grid only steering; --quick for the old
                                                single finer grid.
                                                --fields GHz[,GHz] map.svg keeps the fields at those frequencies
                                                and draws |E|, |H|, energy density and surface current density
                                                on cut planes (each trace layer, mid-way between the planes the
                                                barrel crosses, side views along and across), dB colour scale,
                                                per 1 W in; map.gif animates one plane through a cycle
                                                (--field-plane N|name, --field-quantity E|H|energy|current,
                                                --field-db 40 for the scale's depth)
                                                --check openems [--openems-dir DIR] [--openems-exe PATH]
                                                [--openems-cell C] runs the same transition in openEMS (an
                                                independent FDTD, C:\\openEMS by default) and compares the two:
                                                table, compare.svg, both .s2p in DIR; --export-openems DIR only
                                                writes the model; --openems-read DIR reads a finished run
                                                --check fem [--fem-dof N] also solves it with the 3D FEM solver
                                                (HFSS-style: adaptive tetrahedra, second-order elements, wave
                                                ports) and compares; N caps the unknowns (default 650000, about
                                                10 KB of memory each), the first mesh included.
                                                <board> may be a stack-up file (.txt) alone: the via in that
                                                stack-up, without a board
    trace cutout <board> <x0,y0,x1,y1 | via:NET[,HALF]> [--fmin 0] [--fmax 6] [--points 100] [--fem-dof 400000]
              [--lossless] [--order 1|2] [--drive NET[,NET]...] [--all-ports]
              [--value C1=2.2pF]... [--edge-plate [NET]] [--coin X0,Y0,X1,Y1[,TOP:BOTTOM]]...
              [--enclosure LID,FLOOR,GAP] [out.sNp] [smith.svg]
                                                --edge-plate: the board's whole edge plated (GND by default);
                                                --coin: a copper coin (mil; copper layers, 0 the top, through
                                                by default); --enclosure: a metal box, mm (lid over the top
                                                copper, floor under the bottom, walls clear of the outline)
                                                3D FEM cut-out of a board window through every layer, with
                                                every net in it: traces, arcs, pads and pours on each layer,
                                                vias and pins as barrels with their real nets. Each trace that
                                                leaves the window over ground is a wave port (a pair side by
                                                side: one differential port); two-pad parts on the outer
                                                layers are lumped ports as in planar. via:NET centres a
                                                +-HALF mil (120) window on NET's via and its pair's, and
                                                drives only their ports: the other traces leaving are
                                                matched terminations (no extra solves); where the pair
                                                ends on pads inside the window (BGA balls), those get a
                                                lumped port (P to N, 100 ohm; else to a ground pad).
                                                --drive picks the nets for a window, --all-ports drives
                                                every trace. First-order elements by default (--order 2).
    trace planar <board> <layer> <x0,y0,x1,y1> [--fmin 0] [--fmax 6] [--points 100] [--fem-dof 400000]
              [--lossless] [--value C1=2.2pF]... [out.sNp] [smith.svg]
                                                Planar 3D FEM of a window (mil) of an outer layer: traces,
                                                pads, pours and ground vias over the next layer's plane. Each
                                                trace leaving the window is a wave port; each two-pad part is a
                                                lumped port, so its value (from the board, or --value) goes in
                                                afterwards: re-tune a matching network without solving again.
                                                Writes the full N-port and a Smith chart of S11 with the parts.
                                                --fmin/--points: the sweep (fmin 0: fmax/points to fmax).
    3D view of any FEM model (via --check fem, cutout, planar, fem):
              --render FILE.png|FILE.gif|FILE.html|FILE.glb [--field e|h|j|none] [--field-ghz F] [--field-port N]
              [--view AZ,EL[,ZOOM]] [--cut y=MIL|x=MIL|none] [--phase DEG] [--range 40]
              [--size 1200x800] [--copper 1.4] [--no-laminate] [--frames 24] [--geometry-only] [--vectors]
              [--style cad|dark] [--no-outlines] [--air|--no-air] [--tall N (heights times N)]
                                                A realistic ray-cast picture: copper with its thickness, plated
                                                barrels with their holes, pads, antipads, see-through laminate,
                                                wave ports, cut open through the signal via by default. --field e|h
                                                paints |E| or |H| on the cut, j the surface current on the copper
                                                (fields of port N driven, from the final mesh, at F, default the
                                                adaptive frequency). A .gif animates the field through one cycle
                                                (or turns the model without a field). --geometry-only draws it
                                                and stops before solving. --vectors adds a vector plot: E or H
                                                arrows on the cut (dot: out of the face, cross: into it), or
                                                current-flow lines with heads on the copper for j, at --phase
                                                (0 deg without it; a .gif animates them). --style: cad (default:
                                                white backdrop and floor grid, green laminate, gold copper, the
                                                air box in light blue, scale in mm) or dark (the earlier look).
    trace pairsize <board> <layer> [--zdiff 100] [--wmin W] [--wmax W] [--gap S] [--ghz 8] [--next D] [--xtalk 2]
                                                Every track width and gap on a layer that gives the target Zdiff
                                                (2D field solver), ranked by loss, with crosstalk and etch
    trace cascade <load.s1p> [stage.s2p | --line Z@len@Eeff[@dB/in]]... [--ref R] [--step GHz]
                                                Return loss into a chain of two-ports (vias from trace via, lines)
                                                ending in a load such as a chip's port model, input side first
    trace smith <file.sNp>... [--param S11[,S22]] [--markers GHz,GHz] [-o chart.svg]
                                                Smith chart of S11 (or any Sij) from Touchstone files (Trace's
                                                via, FEM, openEMS or a vendor's): curves, markers reading Z,
                                                VSWR and return loss (default markers: start, middle, end)
    trace sparam check <file.sNp>...           Passivity, reciprocity and causality of any Touchstone file (from
                                                Trace, a vendor or another solver); exits 1 if one fails
    trace stitch <board> <net> <out.tracepcb> [--grid 100mil] [--stagger] [--via 16/8] [--layers 1-4]
              [--clearance C] [--edge 20mil] [--area x0,y0,x1,y1]
                                                Stitch a net's pours and planes with vias on a grid, each clear
                                                of other copper and landing on the net on two or more layers
    trace fence <board> <net[,net]> <out.tracepcb> [--ground GND] [--ghz 6 | --pitch P] [--gap G]
              [--rows 1] [--via 16/8] [--layers 1-4] [--on 1,3] [--clearance C]
                                                Line a net's tracks (RF lines, a pair) with ground vias on both
                                                sides, a twentieth of a wavelength apart at GHz (default 6)
    trace autoroute <board> <out.tracepcb> [--nets a,b] [--unroute] [--layers 1,4] [--width 6mil]
                    [--clearance 6mil] [--via 20/10] [--via-cost 60] [--poured]
                                                Route the open connections (of the nets named, or all but the
                                                poured ones unless --poured): tracks and through vias around
                                                what is on the board, shortest first. --unroute takes up the
                                                named nets' routing first. Layers count from 1 (top); planes
                                                are left out by default
    trace teardrops <board> <out.tracepcb> [--nets a,b] [--smd] [--no-vias] [--no-th] [--length 1.0]
              [--width 0.9] [--clearance C] [--remove]
                                                Teardrops where tracks meet vias and through-hole pads (--smd:
                                                surface pads too), kept clear of other nets; --remove takes them off
    trace gloss <board> <out.tracepcb> [--nets a,b] [--no-merge] [--keep-dangling] [--corners] [--clearance C]
                                                Tidy routing: zero-length and duplicate tracks, straight joins
                                                merged, dangling ends cut back, square corners chamfered (--corners)
    trace swap <board> <part> <pin> <pin> <out.tracepcb>
    trace erc <sheet.SchDoc|project.PrjPcb|top.kicad_sch|sch.tracesch> [--all] [--scope automatic|flat|hierarchical|strict|global]
    trace netlist <sheet.SchDoc|project.PrjPcb|top.kicad_sch|sch.tracesch> [out.txt|out.NET] [--net NAME] [--part U1] [--protel] [--scope S]
                                                The sheets' nets: one line per net, its name and its pins
                                                (part.pin); --net or --part keep the nets with that name or part;
                                                a .NET file (or --protel) is Protel/Altium: parts, then nets
    trace spice <sheets|project|tracesch> <out.cir> [op | tran STEP STOP [START [MAXSTEP]] | ac N START STOP]
                [--sim ngspice|ltspice] [--lib FILE]... [--startup] [--meas LINE]...
                [--load-step NODE:I1:I2:AT[:RISE[:WIDTH]]] [--power out=N,in=V1,load=R1+R2,sw=N,l=L1,from=,to=,tol=%]
                [--loop PART:PIN] [--fra PART:PIN:F1:F2:N[:AMP[:SETTLE[:CYCLES]]]] [--sweep PART=V1,V2,...]...
                [--rth PARTS=K/W]... [--tol PARTS=TOL%]... [--mc RUNS[:gauss] | --wc] [--seed N]
                [--run [v(node) ...]]
                                                The sheets as a SPICE deck (out.asc: an LTspice schematic, its
                                                own symbols joined by net labels): R, C, L (4k7, 1R5, 100nF read right;
                                                C and L parasitics after the value: 22uF Rser=5m Lser=1n, 4.7uH
                                                DCR=20m), D (pins A, K), Q (C, B, E), M (D, G, S: LTspice's VDMOS
                                                parts such as Si4410DY), V and I sources (DC 5, AC 1, PULSE(...),
                                                PWL(...)), any part whose description starts SPICE: (its own line,
                                                {1} for pin 1's node, {D} its designator: LT regulators, vendor
                                                MOSFETs, with --lib LT8610.sub); GND nets are node 0. --run solves
                                                it in ngspice (PATH, TRACE_NGSPICE) or LTspice (TRACE_LTSPICE, its
                                                install folder) and writes out.csv (AC in dB, deg). --power prints
                                                Vout and ripple, start-up (rise, overshoot, settling), switching
                                                frequency, duty and jitter on sw=, efficiency (in= source, load=
                                                parts), the inductor l=, over the last 20% (from=, to=); --load-step
                                                adds a current step and measures its dip and recovery (tol=1%).
                                                --loop breaks the loop at a pin (e.g. R5:1, the divider's top) for
                                                an ac run: loop gain, crossover, phase and gain margin, out_loop.csv;
                                                --fra does it by sines in transient runs (switching regulators):
                                                N frequencies F1..F2, AMP volts, SETTLE s first, CYCLES measured
                                                --sweep runs every combination of the listed values (V1=DC 9,DC 12,
                                                DC 16 and R9=1,3.3,33: corners) and prints one table of Vout,
                                                ripple, overshoot, efficiency, load step and margins, out_corners.csv;
                                                Part temperatures: ambient (--power ambient=25) plus loss times
                                                --rth (D1=60 K/W) or a typical figure for a diode's or transistor's
                                                footprint (SMA 100, SOT-23 300, DPAK 50); chip resistors against
                                                their size's rating (0603 = 0.1 W). --tol gives parts tolerances (R, C, L, sources' DC) for Monte Carlo
                                                (--mc 100, uniform; 100:gauss, tol at 3 sigma) or worst case (--wc,
                                                every extreme, up to 8 parts): min, mean, max, sigma of each, out_runs.csv
    trace hierarchy <project.PrjPcb|top.kicad_sch|sch.tracesch> [--scope S]
                                                Sheet tree, and how the sheets' nets join (the project's
                                                net identifier scope unless --scope says)
    trace schedit <sheet.SchDoc|project.PrjPcb|top.kicad_sch|sch.tracesch> <script.txt> <out.tracesch>
                                                Scripted sheet changes, a line each: dni REF..., value REF TEXT,
                                                delete REF... (with the wires and labels only they use),
                                                copy SHEET DX DY OLD=NEW... [nets OLD=NEW... (A*=B* prefixes)]
                                                text SHEET OLD | NEW
                                                redraw SHEET|*: ICs with their R/C/L wired to the pins
                                                style: title, heading, note, titleblock, newsheet,
                                                box, line, arrow, row (block diagrams, tables)
                                                tidy REF... | tidy * (crowded symbols: wider body, stacked pins once)
                                                attach REF... | attach * (wire labelled R/C/L to their IC pin where free)
    trace annotate <sheet.SchDoc|project.PrjPcb|top.kicad_sch|sch.tracesch> <out.tracesch> [--all] [--down] [--start N] [--per-sheet 100]
    trace fanout <board> <U1[,U2]> <out.tracepcb> [--via 18/8] [--layers 1-4] [--in-pad] [--inward]
              [--skip-rows N] [--width W] [--clearance C] [--no-net]
                                                Fan out BGA and other surface parts: a short track from each
                                                pad to a via between the pads (away from the centre), or a via
                                                in the pad; outer rows can be left for surface routing
    trace testpoints <board> [out.tracepcb] [--top|--both] [--smd] [--no-vias] [--no-th] [--size 0.5mm]
              [--spacing 1.27mm] [--clearance 0.5mm] [--edge 2mm] [--tented] [--fresh] [--report out.csv]
                                                Test points for bed-of-nails or flying-probe test: one probe point
                                                per net (bottom side by default) on a via or pad big enough, clear
                                                of parts, the edge and other probes; coverage and the nets missed
    trace reuse <board> <U1,R1,C1,...> <U2> <out.tracepcb> [--margin 1mm] [--keep-routing]
                                                Copy a laid-out block onto another instance of it: the parts
                                                listed (anchor first) are matched with the copy's through their
                                                nets, starting from the copy's anchor U2, placed alike, and the
                                                block's tracks, arcs and vias copied with the copy's nets (the
                                                copy's own routing there is taken up first, unless --keep-routing)
    trace clear3d <board> [--clearance 0.25mm] [--max-top 10mm] [--max-bottom 3mm] [--no-models]
                  [--no-estimate] [--no-edge]
                                                3D clearance: part bodies (their 3D models, or boxes estimated
                                                from the pads) that run into each other or come closer than
                                                --clearance, parts taller or lower than the board's Height rules
                                                or the limits given, and bodies over the board edge
    trace nettie <board> <part[,part]> <out.tracepcb> [--remove]
                                                Mark parts as net ties: their own copper may join their nets
                                                (parts named NT…, or with a NetTie footprint, already are)
    trace variants <board>                      Assembly variants (read from the Altium project beside a PcbDoc):
                                                parts not fitted and changed in each. Any command takes
                                                --variant <name> to make its BOM, pick and place, assembly
                                                drawing or STEP for that variant
    trace stackup <board> [out.txt]             Print the board's stack-up as a stack-up file (name, kind,
                                                thickness, Er, Df, material; at=GHz, rough=um, etch=);
                                                edit it and give it back with --stackup
    trace validate [--quick] [out.txt]          Accuracy checks: the field, IR drop and 3D via solvers against
                                                exact answers, the 2D solver and finer grids (--quick: no 3D)
    trace stubs <board> [out.tracepcb]          Via stubs on nets with a stub rule (default: pair nets, 10 mil);
                                                with out, backdrill those too long and save the board
    trace view <board> [out.html]               Open the board in the viewer (in your browser)
    trace convert <file> <out.json>             Export to Trace's open JSON model
    trace convert <file> <out.kicad_pcb>        Write a KiCad board (KiCad 7 and later)
    trace convert <file> <out.PcbDoc>           Write an Altium Designer board
    trace convert <lib.kicad_sym> <out.SchLib>  Write KiCad symbols as an Altium schematic library
    trace convert <file> <out.xml>              Write an IPC-2581 (revision C) file
    trace convert <file> <out.dxf>              Write every layer of a board as a DXF (mm)
    trace convert <file.SchDoc> <out.svg>       Draw a schematic sheet as SVG
    trace convert <sheet.SchDoc|project.PrjPcb|top.kicad_sch|sch.tracesch> <out.pdf> [--sheets a,b,c*]
                                                Draw the sheets as one PDF, a page per sheet (--sheets: only
                                                those, a trailing * matches a prefix)
    trace convert <file.SchDoc> <out.SchDoc>    Write a schematic sheet as an Altium sheet
    trace convert <top.kicad_sch> <out.tracesch>  Read a KiCad schematic and every sheet below it
    trace convert <file.tracesch|top.kicad_sch> <folder>      Write every sheet of a Trace schematic as Altium sheets
    trace fab <board> <out.zip|folder> [--x1] [--drill-inch] [--drill-merge] [--check]
                                                Gerber X2, drill, IPC-356, pick-and-place and BOM files;
                                                --x1 leaves out the X2 attributes, --drill-inch writes
                                                inch drill files, --drill-merge puts plated and
                                                non-plated holes in one file, --check reads the files
                                                back and compares layers, holes, nets, parts, outline
    trace odb <board> <out.tgz|folder>          ODB++ job: layers, drills, parts and nets in one package
    trace assembly <board> <out.pdf> [--a4]     Assembly drawing: top and bottom views with part bodies,
                                                designators and pin 1 marks, then the parts list (A3)
    trace outjob <board> [job.traceoutjob] [out folder]
                                                Output Job: every output of the job (the board's saved
                                                one, else all: Gerber, drill, IPC-356, fab drawing,
                                                ODB++, IPC-2581, BOM, pick and place, test points,
                                                assembly drawing, STEP, DXF), each in its folder
    trace outjob --new <job.traceoutjob>        Write the default job to edit
    trace multiboard --new <out.tracemb> <board> <board> [...]
                                                A multi-board project: the boards, where each sits, and
                                                the connectors that mate (guessed from matching nets)
    trace multiboard <file.tracemb>             Check it: each mated pin pair's nets (a net meeting no
                                                net is an error, names that differ a warning), then the
                                                system nets joined through the connectors
    trace multiboard <file.tracemb> step <out.step> [--no-models] [--vias]
                                                The whole product as one STEP assembly, each board where
                                                its module sits
    trace step <board> <out.step> [--vias] [--no-parts] [--no-models] [--min-hole 0.3]
                                                STEP (AP214) model for mechanical CAD: the board solid with its
                                                cut-outs and holes (vias with --vias, mm), parts as their
                                                own 3D models and bodies (boxes with --no-models or none),
                                                copper coins, plated edges, bond wires, the enclosure
    trace fabdrawing <board> <out.pdf> [--a4]   Fabrication drawing: outline with drill symbols and
                                                dimensions, drill table, notes, then the stack-up (A3)
    trace layers <gerber folder|zip|board>      Show which layer each Gerber or drill file was taken as
                                                (for a board, its stack-up)
    trace symbols <lib.SchLib|IntLib|kicad_sym> [out.svg]
                                                List the symbols of a schematic library;
                                                with out, draw them all as SVG
    trace symwizard <pins.csv> <name> <lib.SchLib> [--split-power]
                                                Lay a box symbol out from a pin list (number, name,
                                                type, side) and add it to the library (made if new)
    trace update-symbols <sheet.SchDoc> <lib.SchLib> <out.SchDoc>
                                                Redraw the sheet's placed parts from the library's
                                                components, wires following moved pins
    trace newboard <sheets> <out.tracepcb> --lib <lib|board>... [--flat|--hier]
                                                A new board from the sheets (Update PCB on an empty board):
                                                each part whose footprint a library holds, with its nets
    trace fpwizard <spec.txt> <out.tracelib|.PcbLib>
                                                IPC-7351B footprints from a spec, one per line: NAME chip R|C|L
                                                l= w= t= h=, gull, nolead or bga (sizes nom, nom:tol or min..max)
    trace arrange <board> <plan.txt> <out.tracepcb> [--from BOARD]
                                                First placement: outline W H, from (BOARD's places), pack X0 Y0
                                                X1 Y1 [bottom] [gap=MM] | sheets/designators (IC + its parts)
                                                put, move, chain, clear, hug, unclash (see arrange.rs)
    trace footprints <lib|board> [out]          List the footprints of a .PcbLib, .IntLib, .tracelib,
                                                .kicad_mod, .pretty folder or board;
                                                with out, save them as a Trace library (.tracelib)
                                                or an Altium one (.PcbLib)
";

/// A stack-up file given with --stackup, put on every board loaded.
/// The realistic 3D picture asked for with --render (any FEM command).
static RENDER: std::sync::OnceLock<RenderOpts> = std::sync::OnceLock::new();

#[derive(Clone, Debug)]
struct RenderOpts {
    out: Vec<String>,
    view: trace_core::render3d::View,
    /// None: the default cut through a signal barrel; Some(None): no cut.
    cut: Option<Option<(usize, f64)>>,
    field_ghz: Option<f64>,
    port: usize,
    frames: usize,
    /// Draw the geometry and stop before solving.
    only: bool,
    copper: f64,
    /// The air box: shown or not (else by what is drawn).
    air: Option<bool>,
    /// Heights drawn this many times too tall.
    tall: Option<f64>,
}

impl RenderOpts {
    /// Takes --render FILE (.png or .gif, repeatable) and its options out
    /// of the arguments.
    fn take(args: &mut Vec<String>) -> Result<Option<RenderOpts>, String> {
        // (`trace fields` has a --range of its own.)
        if args.first().is_some_and(|a| a == "fields") {
            return Ok(None);
        }
        let mut r = RenderOpts {
            out: Vec::new(),
            // The CAD look (white, green laminate, gold copper) unless
            // --style dark.
            view: trace_core::render3d::View {
                style: trace_core::render3d::Style::Cad,
                ..trace_core::render3d::View::default()
            },
            cut: None,
            field_ghz: None,
            port: 0,
            frames: 24,
            only: false,
            copper: 1.4,
            air: None,
            tall: None,
        };
        let mut i = 0;
        let mut any = false;
        while i < args.len() {
            let a = args[i].clone();
            let val = |i: usize| args.get(i + 1).cloned().ok_or(format!("{a} needs a value"));
            let n = match a.as_str() {
                "--render" => {
                    r.out.push(val(i)?);
                    2
                }
                "--field" => {
                    let v = val(i)?;
                    r.view.overlay =
                        trace_core::render3d::Overlay::parse(&v).ok_or("--field e|h|j|none")?;
                    2
                }
                "--view" => {
                    let v = val(i)?;
                    let p: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if p.len() < 2 {
                        return Err("--view AZ,EL[,ZOOM] (degrees)".into());
                    }
                    r.view.az = p[0];
                    r.view.el = p[1];
                    if let Some(z) = p.get(2) {
                        r.view.zoom = *z;
                    }
                    2
                }
                "--cut" => {
                    let v = val(i)?.to_ascii_lowercase();
                    r.cut = Some(if v == "none" {
                        None
                    } else {
                        let (ax, at) = v.split_once('=').ok_or("--cut x=MIL|y=MIL|none")?;
                        let ax = match ax {
                            "x" => 0,
                            "y" => 1,
                            _ => return Err("--cut x=MIL|y=MIL|none".into()),
                        };
                        Some((ax, at.parse().map_err(|_| "--cut x=MIL|y=MIL|none")?))
                    });
                    2
                }
                "--phase" => {
                    r.view.phase = Some(val(i)?.parse().map_err(|_| "--phase DEG")?);
                    2
                }
                "--field-ghz" => {
                    r.field_ghz = Some(val(i)?.parse().map_err(|_| "--field-ghz GHz")?);
                    2
                }
                "--field-port" => {
                    let p: usize = val(i)?.parse().map_err(|_| "--field-port N (from 1)")?;
                    r.port = p.max(1) - 1;
                    2
                }
                "--range" => {
                    r.view.range_db = val(i)?.parse().map_err(|_| "--range DB")?;
                    2
                }
                "--frames" => {
                    r.frames = val(i)?.parse().map_err(|_| "--frames N")?;
                    2
                }
                "--size" => {
                    let v = val(i)?;
                    let (w, h) = v.split_once('x').ok_or("--size WxH")?;
                    r.view.w = w.parse().map_err(|_| "--size WxH")?;
                    r.view.h = h.parse().map_err(|_| "--size WxH")?;
                    2
                }
                "--copper" => {
                    r.copper = val(i)?.parse().map_err(|_| "--copper MIL")?;
                    2
                }
                "--no-laminate" => {
                    r.view.laminate = false;
                    1
                }
                "--no-air" => {
                    r.air = Some(false);
                    1
                }
                "--air" => {
                    r.air = Some(true);
                    1
                }
                "--tall" => {
                    r.tall = Some(val(i)?.parse().map_err(|_| "--tall N (heights times N)")?);
                    2
                }
                "--no-outlines" => {
                    r.view.outlines = false;
                    1
                }
                "--style" => {
                    r.view.style =
                        trace_core::render3d::Style::parse(&val(i)?).ok_or("--style cad|dark")?;
                    2
                }
                "--vectors" | "--arrows" => {
                    r.view.vectors = true;
                    1
                }
                "--geometry-only" => {
                    r.only = true;
                    1
                }
                _ => 0,
            };
            if n == 0 {
                i += 1;
            } else {
                any = true;
                args.drain(i..i + n);
            }
        }
        if !any {
            return Ok(None);
        }
        if r.out.is_empty() {
            return Err("3D view options need --render FILE.png|FILE.gif".into());
        }
        Ok(Some(r))
    }

    /// The field request for the solver (an overlay asked for).
    fn ask(&self, f_adapt: f64) -> Option<trace_core::fem3d::FieldAsk> {
        (self.view.overlay != trace_core::render3d::Overlay::None).then(|| {
            trace_core::fem3d::FieldAsk {
                f_ghz: self.field_ghz.unwrap_or(f_adapt),
                port: self.port,
                points: 1_500_000,
                weights: Vec::new(),
                each: None,
                planes: Vec::new(),
            }
        })
    }
}

/// The fields to keep for --render, if asked.
fn render_ask(f_adapt: f64) -> Option<trace_core::fem3d::FieldAsk> {
    RENDER.get().and_then(|r| r.ask(f_adapt))
}

/// Saves the --render pictures of `model` (with `fields` when solved).
/// Returns true when only the geometry was asked for (stop there).
fn render_model(
    model: &trace_core::fem3d::Model,
    fields: Option<&trace_core::fem3d::FieldGrid>,
    title: &str,
) -> Result<bool, String> {
    use trace_core::render3d;
    let Some(r) = RENDER.get() else {
        return Ok(false);
    };
    let interactive = |o: &String| {
        let low = o.to_ascii_lowercase();
        low.ends_with(".html") || low.ends_with(".htm") || low.ends_with(".glb")
    };
    // The interactive view (.html, .glb): the geometry, written before the
    // solve; with nothing else asked for, stop there.
    if fields.is_none() {
        for o in r.out.iter().filter(|o| interactive(o)) {
            let low = o.to_ascii_lowercase();
            let bytes = if low.ends_with(".glb") {
                trace_core::view3d::glb(model, title)
            } else {
                trace_core::view3d::html(model, title).into_bytes()
            };
            std::fs::write(o, bytes).map_err(|e| e.to_string())?;
            println!("Saved {o} (interactive 3D view)");
        }
        if r.out.iter().all(interactive) {
            return Ok(true);
        }
    }
    // Fields are drawn after the solve.
    if fields.is_none() && !r.only && r.view.overlay != render3d::Overlay::None {
        return Ok(false);
    }
    let t0 = std::time::Instant::now();
    // Both halves of a model split at a symmetry plane.
    let whole = model.whole();
    let both = fields.map(|g| g.whole(model));
    let fields = both.as_ref();
    let mut v = r.view.clone();
    let current = v.overlay == render3d::Overlay::J;
    let mut sc = render3d::Scene::new(&whole, r.copper, 1.0);
    // An antenna's board is thin and its box all air: the current is seen
    // whole, without the box, the layers drawn apart.
    let airy = sc.airy();
    let tall = r.tall.unwrap_or(if airy && current { 4.0 } else { 1.0 });
    if tall > 1.0 {
        sc = render3d::Scene::stretched(&whole, r.copper, 1.0, tall);
    }
    v.air = r.air.unwrap_or(!airy || !current);
    v.cut = match r.cut {
        None if airy && current => None,
        None => Some(sc.default_cut()),
        Some(c) => c,
    };
    v.title = title.to_string();
    for o in r.out.iter().filter(|o| !interactive(o)) {
        let low = o.to_ascii_lowercase();
        if low.ends_with(".gif") {
            // Animations: a smaller picture, one ray per pixel.
            let mut vg = v.clone();
            vg.w = vg.w.min(800);
            vg.h = vg.h * vg.w / v.w.max(1);
            vg.samples = 1;
            let frames = render3d::frames(&sc, fields, &vg, r.frames);
            std::fs::write(o, trace_core::emfield::gif_adaptive(&frames, 8))
                .map_err(|e| e.to_string())?;
        } else {
            let pic = render3d::render(&sc, fields, &v);
            std::fs::write(o, trace_core::emfield::png(&pic)).map_err(|e| e.to_string())?;
        }
        println!("Saved {o} (3D view, {:.1} s)", t0.elapsed().as_secs_f64());
    }
    Ok(r.only)
}

static STACKUP: std::sync::OnceLock<trace_core::Stackup> = std::sync::OnceLock::new();
/// The assembly variant outputs are made for (`--variant`).
static VARIANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Runs the command in the process's arguments (after the program name).
pub fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    match RenderOpts::take(&mut args) {
        Ok(Some(r)) => {
            let _ = RENDER.set(r);
        }
        Ok(None) => {}
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--stackup") {
        let Some(path) = args.get(i + 1).cloned() else {
            eprintln!("error: --stackup needs a file");
            return ExitCode::FAILURE;
        };
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| trace_core::stackfile::parse(&t))
        {
            Ok(st) => {
                let _ = STACKUP.set(st);
            }
            Err(e) => {
                eprintln!("error: {path}: {e}");
                return ExitCode::FAILURE;
            }
        }
        args.drain(i..i + 2);
    }
    if let Some(i) = args.iter().position(|a| a == "--variant") {
        let Some(name) = args.get(i + 1).cloned() else {
            eprintln!("error: --variant needs a name");
            return ExitCode::FAILURE;
        };
        let _ = VARIANT.set(name);
        args.drain(i..i + 2);
    }
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--version" | "-V" | "version"] => {
            println!("trace {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        ["inspect", file] => inspect(file),
        ["pairs", file] => pairs(file, "5mil"),
        ["pairs", file, skew] => pairs(file, skew),
        ["fem", kind, rest @ ..] => fem(kind, rest),
        ["coupler", rest @ ..] => coupler::run(rest).map_err(|e| e.into()),
        ["reflectionless", rest @ ..] => coupler::reflectionless(rest).map_err(|e| e.into()),
        ["hybrid", rest @ ..] => coupler::hybrid(rest).map_err(|e| e.into()),
        ["amp", rest @ ..] => amp::run(rest).map_err(|e| e.into()),
        ["viadesign", rest @ ..] => viadesign::run(rest).map_err(|e| e.into()),
        ["pull", rest @ ..] => pull::run(rest).map_err(|e| e.into()),
        ["circuit", rest @ ..] => circuit::run(rest).map_err(|e| e.into()),
        ["channel", rest @ ..] => channel::run(rest).map_err(|e| e.into()),
        ["matching", rest @ ..] => matching::run(rest).map_err(|e| e.into()),
        ["divider", kind, rest @ ..] => divider::run(kind, rest).map_err(|e| e.into()),
        ["muxmetal", rest @ ..] => muxmetal::run(rest).map_err(|e| e.into()),
        ["horn", rest @ ..] => horn::run(rest).map_err(|e| e.into()),
        ["mux", rest @ ..] => mux::run(rest).map_err(|e| e.into()),
        ["lpda", rest @ ..] => lpda::run(rest).map_err(|e| e.into()),
        ["filter", "cavity-box", rest @ ..] => cavity::run(rest),
        ["filter", kind, rest @ ..] => filter::run(kind, rest).map_err(|e| e.into()),
        ["optimize" | "optimise", "pad", file, pad, rest @ ..] => optimize_pad(file, pad, rest),
        ["optimize" | "optimise", "sma", which, rest @ ..] => sma::run(which, rest),
        ["optimize" | "optimise", "launch", rest @ ..] => optimize_launch(rest),
        ["optimize" | "optimise", "antenna", kind, rest @ ..] => {
            optimize_antenna(kind, rest).map_err(|e| e.into())
        }
        ["bench", dir, rest @ ..] => bench(dir, rest).map_err(|e| e.into()),
        ["smith", rest @ ..] if !rest.is_empty() => smith(rest),
        ["rules", file] => rules(file),
        ["rules", file, "--params"] => rules_params(file),
        ["rules", file, "--check"] => rules_check(file),
        ["rules", file, "--net", net] => rules_net(file, net),
        ["rules", file, "--defaults", "-o", out] => rules_edit(file, out, |b| {
            if !b.rules.is_empty() {
                return Err("the board has rules already".into());
            }
            b.rules = trace_core::rules::defaults(b);
            Ok(format!("added {} default rules", b.rules.len()))
        }),
        ["rules", file, "--add", kind, scope, rest @ ..] => {
            let (kv, out) = match rest {
                [kv @ .., "-o", out] => (kv, *out),
                _ => {
                    eprint!("{USAGE}");
                    return ExitCode::from(2);
                }
            };
            rules_edit(file, out, |b| {
                let mut r = trace_core::rules::new_rule(&b.rules, kind);
                r.scope[0] = scope.to_string();
                for item in kv {
                    let (k, v) = item.split_once('=').ok_or("parameters are KEY=VALUE")?;
                    trace_core::rules::set_param(&mut r, k, v);
                }
                if let Err(e) = trace_core::rules::check_scope(scope) {
                    return Err(format!("scope does not read: {e}").into());
                }
                // A rule for some nets goes ahead of the rules for all.
                if !scope.trim().eq_ignore_ascii_case("all") {
                    for x in b
                        .rules
                        .iter_mut()
                        .filter(|x| x.kind.eq_ignore_ascii_case(&r.kind))
                    {
                        x.priority += 1;
                    }
                    r.priority = 1;
                }
                let said = format!("added {} ({}) at priority {}", r.name, r.kind, r.priority);
                b.rules.push(r);
                Ok(said)
            })
        }
        ["check", file] => check(file),
        ["returns", file] => returns(file, None),
        ["returns", file, "--fix", out] => returns_fix(file, out),
        ["returns", file, net] => returns(file, Some(net)),
        ["drc", file] => drc(file, 15),
        ["drc", file, "--all"] => drc(file, usize::MAX),
        ["impedance", file] => impedance(file, false),
        ["impedance", file, "--field"] => impedance(file, true),
        ["fields", file, rest @ ..] => fields_cmd(file, rest),
        ["field", file] => field_layers(file),
        ["field", file, layer, w, rest @ ..] => field_one(file, layer, w, rest),
        ["panel", file, grid, out, rest @ ..] => panel(file, grid, out, rest),
        ["pindelay", file, part, rest @ ..] => pin_delay(file, part, rest),
        ["match", file, nets, rest @ ..] => match_nets(file, nets, rest),
        ["sim", file, from, to, rest @ ..] => sim(file, from, to, rest),
        ["ir", file, net, rest @ ..] => ir(file, net, rest),
        ["pdn", file, net, rest @ ..] => pdn_cmd(file, net, rest),
        ["via", file, from, to, rest @ ..] => via(file, from, to, rest),
        ["planar", file, layer, win, rest @ ..] => planar(file, layer, win, rest),
        ["cutout", file, win, rest @ ..] => planar(file, "all", win, rest),
        // The cut-out as an HFSS script (not solved here).
        ["hfss", file, win, out, rest @ ..] => {
            let mut a: Vec<&str> = rest.to_vec();
            a.extend(["--hfss", *out]);
            planar(file, "all", win, &a)
        }
        ["zcheck", file, rest @ ..] => zcheck_cmd(file, rest),
        ["path" | "pathloss", file, rest @ ..] => path_cmd(file, rest),
        ["rf" | "rfreport", file, rest @ ..] => rf_cmd(file, rest),
        ["lc", value, rest @ ..] => lc_cmd(value, rest),
        ["compare" | "diff", a, b, rest @ ..] => compare_cmd(a, b, rest),
        ["flex", file, rest @ ..] => flex_cmd(file, rest),
        ["thermal", file, rest @ ..] => thermal_cmd(file, rest),
        ["bus", file, rest @ ..] => bus_cmd(file, rest),
        ["emi", file, rest @ ..] => emi_cmd(file, rest),
        ["bom", file, rest @ ..] => bom_cmd(file, rest),
        ["pairsize", file, layer, rest @ ..] => pairsize(file, layer, rest),
        ["validate", rest @ ..] => validate(rest),
        ["stitch", file, net, out, rest @ ..] => stitch_cmd(file, net, out, rest),
        ["autoroute", file, out, rest @ ..] => autoroute_cmd(file, out, rest),
        ["teardrops", file, out, rest @ ..] => teardrops_cmd(file, out, rest),
        ["gloss", file, out, rest @ ..] => gloss_cmd(file, out, rest),
        ["fanout", file, parts, out, rest @ ..] => fanout_cmd(file, parts, out, rest),
        ["reuse", file, block, anchor, out, rest @ ..] => reuse_cmd(file, block, anchor, out, rest),
        ["clear3d", file, rest @ ..] => clear3d_cmd(file, rest),
        ["nettie", file, parts, out] => nettie_cmd(file, parts, out, true),
        ["nettie", file, parts, out, "--remove"] => nettie_cmd(file, parts, out, false),
        ["variants", file] => board(file).map(|b| print!("{}", trace_core::variant::summary(&b))),
        ["testpoints", file, rest @ ..] => testpoints_cmd(file, rest),
        ["erc", file, rest @ ..] => erc_cmd(file, rest),
        ["netlist", file, rest @ ..] => netlist_cmd(file, rest),
        ["spice", file, out, rest @ ..] => spice_cmd(file, out, rest),
        ["hierarchy", file, rest @ ..] => hierarchy_cmd(file, rest),
        ["swap", file, part, a, b, out] => swap_cmd(file, part, a, b, out),
        ["annotate", file, out, rest @ ..] => annotate_cmd(file, out, rest),
        ["schedit", file, script, out] => schedit_cmd(file, script, out),
        ["fence", file, nets, out, rest @ ..] => fence_cmd(file, nets, out, rest),
        ["stackup", file] => stackup(file, None),
        ["stackup", file, out] => stackup(file, Some(out)),
        ["cascade", load, rest @ ..] => cascade(load, rest),
        ["sparam", "check", files @ ..] if !files.is_empty() => sparam_check(files),
        ["sparam", "compare", a, b, rest @ ..] => compare_sparams(a, b, rest).map_err(|e| e.into()),
        ["stubs", file] => stubs(file, None),
        ["stubs", file, out] => stubs(file, Some(out)),
        ["convert", file, out] => convert(file, out),
        ["convert", file, out, "--sheets", list] if out.to_ascii_lowercase().ends_with(".pdf") => {
            schematic_pdf(file, out, Some(list))
        }
        ["layers", file] => layers(file),
        ["fab", file, out, rest @ ..] => fab(file, out, rest),
        ["odb", file, out] => odb(file, out),
        ["assembly", file, out] => assembly(file, out, trace_export::Paper::A3),
        ["assembly", file, out, "--a4"] => assembly(file, out, trace_export::Paper::A4),
        ["step", file, out, rest @ ..] => step_cmd(file, out, rest),
        ["outjob", "--new", out] => {
            std::fs::write(out, trace_core::outjob::OutputJob::default().to_json())
                .map(|_| println!("Wrote {out}: every output, edit it to taste"))
                .map_err(Into::into)
        }
        ["outjob", file, rest @ ..] => outjob_cmd(file, rest),
        ["multiboard", "--new", out, boards @ ..] => multiboard_new(out, boards),
        ["multiboard", file] => multiboard_cmd(file),
        ["multiboard", file, "step", out, rest @ ..] => multiboard_step(file, out, rest),
        ["fabdrawing", file, out] => fab_drawing(file, out, trace_export::Paper::A3),
        ["fabdrawing", file, out, "--a4"] => fab_drawing(file, out, trace_export::Paper::A4),
        ["symbols", file] => symbols(file, None),
        ["symbols", file, out] => symbols(file, Some(out)),
        ["symwizard", pins, name, lib] => symwizard(pins, name, lib, false),
        ["symwizard", pins, name, lib, "--split-power"] => symwizard(pins, name, lib, true),
        ["update-symbols", sheet, lib, out] => update_symbols(sheet, lib, out),
        ["newboard", file, out, rest @ ..] => newboard_cmd(file, out, rest),
        ["fpwizard", spec, out] => fpwizard_cmd(spec, out),
        ["arrange", file, plan, out, rest @ ..] => arrange_cmd(file, plan, out, rest),
        ["footprints", file] => footprints(file, None),
        ["footprints", file, out] => footprints(file, Some(out)),
        ["view", file] => view_board(file, None),
        ["view", file, out] => view_board(file, Some(out)),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type Res = Result<(), Box<dyn std::error::Error>>;

/// Adds a box symbol laid out from a pin list to a `.SchLib`.
fn symwizard(pins: &str, name: &str, lib: &str, split: bool) -> Res {
    let text = std::fs::read_to_string(pins)?;
    let list = trace_core::symbol::parse_pin_list(&text);
    if list.is_empty() {
        return Err("no pins in the list".into());
    }
    let mut def = trace_core::symbol::SymbolDef::from_pin_list(name, &list);
    if split {
        def.split_power_part();
    }
    let mut file = if std::path::Path::new(lib).exists() {
        trace_altium::read_schlib_file(lib)?
    } else {
        let stem = std::path::Path::new(lib)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        trace_altium::SchLibFile::new(&stem)
    };
    for p in def.problems() {
        println!("  check: {p}");
    }
    file.symbols.retain(|d| !d.name.eq_ignore_ascii_case(name));
    file.symbols.push(def);
    std::fs::write(lib, file.write()?)?;
    let d = file.symbols.last().unwrap();
    println!(
        "{lib}: {name} with {} pins on {} part(s); {} components in the library",
        d.pins.len(),
        d.parts,
        file.symbols.len()
    );
    Ok(())
}

/// Redraws a sheet's placed parts from a library.
fn update_symbols(sheet: &str, lib: &str, out: &str) -> Res {
    let mut s = trace_altium::read_schdoc(sheet)?;
    let file = trace_altium::read_schlib_file(lib)?;
    let mut total = 0;
    for i in 0..file.symbols.len() {
        let parts = file.lib_symbols(i);
        let rep = s.update_from_library(&parts);
        if rep.updated.is_empty() {
            continue;
        }
        total += rep.updated.len();
        println!(
            "  {:<24} {} part(s): {}; wires moved on {} pin(s){}",
            file.symbols[i].name,
            rep.updated.len(),
            rep.updated.join(" "),
            rep.wires_moved,
            if rep.lost_pins.is_empty() {
                String::new()
            } else {
                format!("; pins gone: {}", rep.lost_pins.join(" "))
            }
        );
    }
    std::fs::write(
        out,
        trace_altium::write_schdoc(&s, Some(std::path::Path::new(sheet)))?,
    )?;
    println!("{out}: {total} part(s) redrawn");
    Ok(())
}

fn is_kicad_sym(file: &str) -> bool {
    let f = file.to_ascii_lowercase();
    f.ends_with(".kicad_sym") || f.trim_end_matches('/').ends_with(".kicad_symdir")
}

/// KiCad's symbols as an Altium library.
fn kicad_symbols(file: &str) -> Result<trace_altium::SchLibFile, Box<dyn std::error::Error>> {
    let name = Path::new(file).file_stem().unwrap_or_default();
    let mut lib = trace_altium::SchLibFile::new(&name.to_string_lossy());
    lib.symbols = trace_kicad::read_symbols(file)?;
    Ok(lib)
}

/// Lists the symbols of a `.SchLib`; with `out`, draws them all on one
/// SVG sheet.
fn symbols(file: &str, out: Option<&str>) -> Res {
    let lib = if file.to_ascii_lowercase().ends_with(".intlib") {
        trace_altium::read_intlib(file)?.symbols
    } else if is_kicad_sym(file) {
        kicad_symbols(file)?.symbol_lib()
    } else {
        trace_altium::read_schlib(file)?
    };
    println!("{}: {} symbols", lib.name, lib.symbols.len());
    for s in &lib.symbols {
        let pins = s.drawing.pins.len();
        println!(
            "  {:<32} {:<5} {:>4} pins  {}  {}",
            s.title(),
            s.symbol.designator,
            pins,
            if s.symbol.footprint.is_empty() {
                "-"
            } else {
                &s.symbol.footprint
            },
            s.symbol.description
        );
    }
    if let Some(out) = out {
        // A grid of symbols, each in a cell as big as the biggest.
        let cell = lib
            .symbols
            .iter()
            .map(|s| s.drawing.size[0].max(s.drawing.size[1]))
            .fold(400.0f64, f64::max)
            + 400.0;
        let cols = (lib.symbols.len() as f64).sqrt().ceil().max(1.0) as usize;
        let rows = lib.symbols.len().div_ceil(cols).max(1);
        let mut sheet = trace_core::Sheet {
            name: lib.name.clone(),
            ..Default::default()
        };
        sheet.drawing.size = [cols as f64 * cell, rows as f64 * cell];
        sheet.drawing.paper = [255, 255, 255];
        for (k, s) in lib.symbols.iter().enumerate() {
            let q = &s.drawing.parts[0];
            let mid = [(q.min[0] + q.max[0]) / 2.0, (q.min[1] + q.max[1]) / 2.0];
            let (c, r) = ((k % cols) as f64, (rows - 1 - k / cols) as f64);
            let at = [(c + 0.5) * cell - mid[0], (r + 0.5) * cell - mid[1]];
            sheet.place_symbol(s, at, &s.symbol.designator);
            sheet.drawing.texts.push(trace_core::SchText {
                at: [(c + 0.5) * cell, r * cell + 100.0],
                text: s.title(),
                size: 80.0,
                color: [0, 0, 0],
                rot: 0,
                just: 1,
                bold: false,
                italic: false,
                wrap: None,
                part: None,
            });
        }
        std::fs::write(out, trace_export::sheet_svg(&sheet))?;
        println!("wrote {out}");
    }
    Ok(())
}

/// Footprints from a spec file through the IPC-7351B wizard, one per line:
/// `NAME chip R|C|L l= w= t= h=`, `NAME gull pins= pitch= span= b= t= d= e= h=
/// [four=1 span2=]`, `NAME nolead nx= ny= pitch= d= e= b= t= h= [ep=WxH]`,
/// `NAME bga rows= cols= pitch= ball= d= e= h=`. Sizes in mm as `nom` or
/// `nom:tol` (plus or minus) or `min..max`; `density=M|N|L` (default N).
fn fpwizard_cmd(spec: &str, out: &str) -> Res {
    use trace_core::fpwizard::{make, ChipKind, Density, Package, Tol};
    let mut lib = trace_core::footprint::Library::default();
    for (n, line) in std::fs::read_to_string(spec)?.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        let at = |m: String| format!("{spec}:{}: {m}", n + 1);
        if w.len() < 2 {
            return Err(at("NAME KIND key=value...".into()).into());
        }
        let kv: std::collections::HashMap<&str, &str> =
            w[2..].iter().filter_map(|x| x.split_once('=')).collect();
        let tol = |k: &str| -> Result<Tol, String> {
            let v = kv.get(k).ok_or_else(|| at(format!("{k}= missing")))?;
            let num = |x: &str| x.parse::<f64>().map_err(|_| at(format!("{k}: {x}")));
            Ok(if let Some((a, b)) = v.split_once("..") {
                Tol::new(num(a)?, num(b)?)
            } else if let Some((a, b)) = v.split_once(':') {
                Tol::pm(num(a)?, num(b)?)
            } else {
                Tol::pm(num(v)?, 0.0)
            })
        };
        let f = |k: &str| tol(k).map(|t| t.nom());
        let u = |k: &str| -> Result<u32, String> {
            kv.get(k)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| at(format!("{k}= missing or not a count")))
        };
        let pkg = match w[1] {
            "chip" => Package::Chip {
                kind: match kv.get("kind").copied().or(w.get(2).copied()) {
                    Some("R") => ChipKind::Resistor,
                    Some("L") => ChipKind::Inductor,
                    _ => ChipKind::Capacitor,
                },
                l: tol("l")?,
                w: tol("w")?,
                t: tol("t")?,
                h: f("h")?,
            },
            "gull" => {
                let four = kv.get("four").is_some_and(|v| *v == "1");
                Package::GullWing {
                    pins: u("pins")?,
                    four_sides: four,
                    pitch: f("pitch")?,
                    span: tol("span")?,
                    span2: if four { tol("span2")? } else { tol("span")? },
                    b: tol("b")?,
                    t: tol("t")?,
                    d: f("d")?,
                    e: f("e")?,
                    h: f("h")?,
                }
            }
            "nolead" => Package::NoLead {
                nx: u("nx")?,
                ny: u("ny")?,
                pitch: f("pitch")?,
                d: tol("d")?,
                e: tol("e")?,
                b: tol("b")?,
                t: tol("t")?,
                exposed: match kv.get("ep") {
                    Some(v) => {
                        let (a, b) = v.split_once('x').ok_or_else(|| at("ep=WxH".into()))?;
                        Some([
                            a.parse().map_err(|_| at("ep".into()))?,
                            b.parse().map_err(|_| at("ep".into()))?,
                        ])
                    }
                    None => None,
                },
                h: f("h")?,
            },
            "bga" => Package::Bga {
                rows: u("rows")?,
                cols: u("cols")?,
                pitch: f("pitch")?,
                ball: f("ball")?,
                d: f("d")?,
                e: f("e")?,
                h: f("h")?,
            },
            k => return Err(at(format!("unknown kind {k}")).into()),
        };
        let den = match kv.get("density").copied() {
            Some("M") => Density::Most,
            Some("L") => Density::Least,
            _ => Density::Nominal,
        };
        let mut fp = make(&pkg, den).map_err(at)?;
        fp.name = w[0].to_string();
        println!("{:45} {:4} pads", fp.name, fp.pads.len());
        lib.footprints.push(fp);
    }
    if out.to_ascii_lowercase().ends_with(".pcblib") {
        let name = Path::new(out)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        std::fs::write(out, trace_export::to_pcblib(&lib, &name)?)?;
    } else {
        lib.save(Path::new(out))?;
    }
    println!("{out}: {} footprints", lib.footprints.len());
    Ok(())
}

/// The footprints of a .PcbLib, .IntLib, .tracelib, or a board's parts
/// (each footprint name once).
fn footprint_lib(file: &str) -> Result<trace_core::footprint::Library, Box<dyn std::error::Error>> {
    use trace_core::footprint::{Footprint, Library};
    let ext = Path::new(file)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    Ok(match ext.as_str() {
        "pcblib" => trace_altium::read_pcblib(file)?,
        "intlib" => trace_altium::read_intlib(file)?.footprints,
        "tracelib" => Library::load(Path::new(file))?,
        "kicad_mod" | "pretty" => Library {
            footprints: trace_kicad::read_footprints(file)?,
            ..Default::default()
        },
        _ => {
            let Design::Board(board) = load(file)? else {
                return Err("not a board or footprint library".into());
            };
            let mut seen = std::collections::HashSet::new();
            let mut lib = Library::default();
            for (i, c) in board.components.iter().enumerate() {
                if seen.insert(c.footprint.to_ascii_uppercase()) {
                    lib.footprints.extend(Footprint::from_part(&board, i));
                }
            }
            lib
        }
    })
}

/// A new board from the sheets: every part whose footprint the libraries
/// hold, with its nets, as Update PCB would put it on an empty board
/// (beside the origin, in rows); the rest listed.
/// First placement from a plan (`trace_core::arrange`): `--from BOARD` is
/// the reference board the plan's `from` copies.
fn arrange_cmd(file: &str, plan: &str, out: &str, rest: &[&str]) -> Res {
    let reference = match rest {
        [] => None,
        ["--from", f] => match load(f)? {
            Design::Board(b) => Some(b),
            _ => return Err("--from: not a board".into()),
        },
        _ => return Err("trace arrange <board> <plan> <out> [--from BOARD]".into()),
    };
    let Design::Board(mut b) = load(file)? else {
        return Err("not a board".into());
    };
    let text = std::fs::read_to_string(plan)?;
    for l in trace_core::arrange::run(&mut b, &text, reference.as_ref())? {
        println!("{l}");
    }
    trace_core::file::save(&b, Path::new(out))?;
    println!("saved {out}");
    Ok(())
}

fn newboard_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    use std::collections::HashMap;
    use trace_core::eco::{Hier, PartInfo, Sources};
    let (given, rest) = take_scope(rest)?;
    let mut library = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--lib" => {
                let f = rest.get(i + 1).ok_or("--lib needs a file")?;
                library.extend(footprint_lib(f)?.footprints);
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let (sheets, saved) = sheets_of(file)?;
    let scope = scope_of(file, &saved, given)?;
    let names: Vec<&str> = sheets.iter().map(|s| s.0.as_str()).collect();
    let drawings: Vec<&trace_core::schematic::Drawing> =
        sheets.iter().map(|s| &s.1.drawing).collect();
    let mut parts: HashMap<String, PartInfo> = HashMap::new();
    for (name, sheet) in &sheets {
        for p in &sheet.drawing.parts {
            let Some(sym) = sheet.symbols.get(p.symbol) else {
                continue;
            };
            parts
                .entry(p.designator.to_ascii_uppercase())
                .or_insert_with(|| PartInfo {
                    footprint: sym.footprint.clone(),
                    value: sym.value.clone(),
                    library_ref: sym.library_ref.clone(),
                    sheet: name.clone(),
                });
        }
    }
    let mut b = Board::default();
    if let Some(st) = STACKUP.get() {
        trace_core::stackfile::apply(&mut b, st)?;
    }
    let sources = Sources {
        parts: Some(&parts),
        library: &library,
        hier: Some(Hier {
            before: &[],
            after: &names,
            scope,
        }),
        keep_removed: false,
    };
    let plan = trace_core::eco::plan_with(
        &[],
        &drawings,
        &std::collections::HashMap::new(),
        &b,
        sources,
    );
    for e in &plan.edits {
        e.apply(&mut b);
    }
    trace_core::connectivity::analyse(&mut b);
    let left: Vec<String> = plan
        .changes
        .iter()
        .map(|c| c.describe())
        .filter(|d| !d.starts_with("Add ") || !d.contains("beside the board"))
        .collect();
    trace_core::file::save(&b, Path::new(out))?;
    println!(
        "{out}: {} parts, {} nets, {} pads from {} sheets; {} footprints in the libraries",
        b.components.len(),
        b.nets.len(),
        b.geometry.pads.len(),
        sheets.len(),
        library.len()
    );
    // Parts left off for want of a footprint, by footprint.
    let mut missing: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut other = Vec::new();
    for d in &left {
        match d.split_once(" is not on the board: footprint ") {
            Some((part, rest)) => missing
                .entry(rest.split(" is not").next().unwrap_or(rest).to_string())
                .or_default()
                .push(part.to_string()),
            None if d.ends_with("has no footprint") && d.starts_with('#') => {}
            None => other.push(d.clone()),
        }
    }
    if !missing.is_empty() {
        let n: usize = missing.values().map(Vec::len).sum();
        println!("{n} parts left off, no footprint in the libraries:");
        for (f, ps) in &missing {
            let shown: Vec<&str> = ps.iter().take(8).map(String::as_str).collect();
            let more = if ps.len() > 8 { " ..." } else { "" };
            println!("  {:4} x {f}: {}{more}", ps.len(), shown.join(" "));
        }
    }
    if !other.is_empty() {
        println!("{} other changes not made or only noted:", other.len());
        for d in other.iter().take(60) {
            println!("  {d}");
        }
        if other.len() > 60 {
            println!("  ... and {} more", other.len() - 60);
        }
    }
    Ok(())
}

fn footprints(file: &str, out: Option<&str>) -> Res {
    let lib = footprint_lib(file)?;
    for f in &lib.footprints {
        let b = f.bounds();
        println!(
            "{:40} {:4} pads  {:7.2} x {:7.2} mm  {}",
            f.name,
            f.pads.len(),
            (b[2] - b[0]) * 0.0254,
            (b[3] - b[1]) * 0.0254,
            f.description
        );
    }
    println!("{} footprints", lib.footprints.len());
    if let Some(out) = out {
        let mut lib = lib;
        lib.version = env!("CARGO_PKG_VERSION").to_string();
        if out.to_ascii_lowercase().ends_with(".pcblib") {
            let name = Path::new(out)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::fs::write(out, trace_export::to_pcblib(&lib, &name)?)?;
        } else {
            lib.save(Path::new(out))?;
        }
        println!("saved {out}");
    }
    Ok(())
}

#[allow(clippy::large_enum_variant)]
enum Design {
    Board(Board),
    Sheet(Sheet),
}

fn load(file: &str) -> Result<Design, Box<dyn std::error::Error>> {
    let mut d = load_file(file)?;
    if let (Design::Board(b), Some(st)) = (&mut d, STACKUP.get()) {
        trace_core::stackfile::apply(b, st)?;
    }
    if let (Design::Board(b), Some(v)) = (&mut d, VARIANT.get()) {
        trace_core::variant::choose(b, Some(v))?;
    }
    Ok(d)
}

fn load_file(file: &str) -> Result<Design, Box<dyn std::error::Error>> {
    let ext = Path::new(file)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref() {
        Some("pcbdoc") => Ok(Design::Board(trace_altium::read_pcbdoc(file)?)),
        Some("schdoc") => Ok(Design::Sheet(trace_altium::read_schdoc(file)?)),
        Some("brd") => Ok(Design::Board(trace_allegro::read_brd(file)?)),
        Some("kicad_pcb") => Ok(Design::Board(trace_kicad::read_pcb(file)?)),
        Some("tracepcb") => Ok(Design::Board(trace_core::file::load(Path::new(file))?)),
        _ if is_fab(file) => Ok(Design::Board(trace_gerber::read_path(file)?.board)),
        _ => {
            Err(format!("{file}: expected a .PcbDoc, .tracepcb, .kicad_pcb, .brd, .SchDoc, Gerber folder or .zip").into())
        }
    }
}

fn is_fab(file: &str) -> bool {
    let p = Path::new(file);
    p.is_dir() || file.to_ascii_lowercase().ends_with(".zip") || trace_gerber::is_fab_file(file)
}

fn layers(file: &str) -> Res {
    if !is_fab(file) {
        // A board: its stack-up.
        return stackup(file, None);
    }
    let t = std::time::Instant::now();
    let imp = trace_gerber::read_path(file)?;
    println!("{:<52} {:<26} Because of", "File", "Taken as");
    for f in &imp.files {
        let role = match f.copper_index {
            Some(i) => format!("{} (L{})", f.role, i + 1),
            None => f.role.clone(),
        };
        println!("{:<52} {:<26} {}", f.file, role, f.reason);
    }
    let g = &imp.board.geometry;
    println!();
    println!(
        "Board: {} copper layers, {} tracks, {} arcs, {} pads, {} vias, {} pours, outline {} points",
        imp.board.stackup.copper_layers().count(),
        g.tracks.iter().filter(|t| matches!(t.layer, trace_core::LayerRef::Copper(_))).count(),
        g.arcs.iter().filter(|t| matches!(t.layer, trace_core::LayerRef::Copper(_))).count(),
        g.pads.len(),
        g.vias.len(),
        g.polygons.len(),
        g.outline.len()
    );
    println!("Nets: {} ({})", imp.board.nets.len(), imp.nets_from);
    for w in imp.warnings.iter().take(10) {
        println!("warning: {w}");
    }
    println!("Read in {:.2} s", t.elapsed().as_secs_f64());
    Ok(())
}

fn board(file: &str) -> Result<Board, Box<dyn std::error::Error>> {
    match load(file)? {
        Design::Board(b) => Ok(b),
        Design::Sheet(_) => Err("this command needs a board (.PcbDoc or .brd)".into()),
    }
}

fn inspect(file: &str) -> Res {
    match load(file)? {
        Design::Board(b) => print_board(&b),
        Design::Sheet(s) => print_sheet(&s),
    }
    Ok(())
}

fn print_board(b: &Board) {
    let copper = b.stackup.copper_layers().count();
    println!(
        "Board: {copper} copper layers, {:.2} mm thick",
        b.stackup.total_thickness().mm()
    );
    println!();
    println!(
        "  {:<16} {:<11} {:>10} {:>6}",
        "Layer", "Type", "Thickness", "Er"
    );
    for l in &b.stackup.layers {
        if matches!(
            l.kind,
            LayerKind::Silkscreen | LayerKind::Paste | LayerKind::Other
        ) {
            continue;
        }
        let er = l
            .dielectric_constant
            .map(|e| format!("{e:.2}"))
            .unwrap_or_default();
        println!(
            "  {:<16} {:<11} {:>7.1} um {:>6}",
            l.name,
            format!("{:?}", l.kind),
            l.thickness.0 as f64 / 1000.0,
            er
        );
    }
    let top = b
        .components
        .iter()
        .filter(|c| c.side == trace_core::Side::Top)
        .count();
    println!();
    println!(
        "Components: {} ({} top, {} bottom)",
        b.components.len(),
        top,
        b.components.len() - top
    );
    let multi: Vec<_> = b.nets.iter().filter(|n| n.pads >= 2).collect();
    let open = multi.iter().filter(|n| !n.is_complete()).count();
    println!(
        "Nets: {} ({} join two or more pads: {} fully routed, {} still open)",
        b.nets.len(),
        multi.len(),
        multi.len() - open,
        open
    );
    println!(
        "Net classes: {}   Differential pairs: {} in {} classes",
        b.net_classes.len(),
        b.diff_pairs.len(),
        b.diff_pair_classes.len()
    );
    println!("Rules: {}", b.rules.len());
    println!(
        "Primitives: {} tracks, {} vias, {} pads, {} polygons",
        b.stats.tracks, b.stats.vias, b.stats.pads, b.stats.polygons
    );
}

fn print_sheet(s: &Sheet) {
    println!("Sheet: {}", s.name);
    println!(
        "Symbols: {}   Wires: {}   Junctions: {}",
        s.symbols.len(),
        s.wires,
        s.junctions
    );
    println!(
        "Net labels: {}   Power ports: {}   Ports: {}",
        s.net_labels.len(),
        s.power_ports.len(),
        s.ports.len()
    );
    if !s.sheet_refs.is_empty() {
        println!("Child sheets: {}", s.sheet_refs.join(", "));
    }
    let mut symbols: Vec<_> = s
        .symbols
        .iter()
        .filter(|x| !x.designator.is_empty())
        .collect();
    symbols.sort_by_key(|x| natural(&x.designator));
    if !symbols.is_empty() {
        println!();
        println!(
            "  {:<10} {:<28} {:<16} {:>5}",
            "Ref", "Part", "Value", "Pins"
        );
        for x in symbols.iter().take(40) {
            println!(
                "  {:<10} {:<28} {:<16} {:>5}",
                x.designator,
                clip(&x.library_ref, 28),
                clip(x.value.as_deref().unwrap_or(""), 16),
                x.pins
            );
        }
        if symbols.len() > 40 {
            println!("  ... and {} more", symbols.len() - 40);
        }
    }
}

fn pairs(file: &str, max_skew: &str) -> Res {
    let b = board(file)?;
    let limit = Length::parse(max_skew).ok_or("max-skew must look like 5mil or 0.1mm")?;
    let mut rows: Vec<_> = b
        .diff_pairs
        .iter()
        .filter_map(|p| {
            let (pos, neg) = (b.net(&p.positive)?, b.net(&p.negative)?);
            let skew = Length((pos.total_length().0 - neg.total_length().0).abs());
            let done = pos.is_complete()
                && neg.is_complete()
                && pos.routed_length.0 > 0
                && neg.routed_length.0 > 0;
            Some((p, pos, neg, skew, done))
        })
        .collect();
    // Finished pairs first, worst skew first: those are the ones to fix.
    rows.sort_by_key(|r| (!r.4, std::cmp::Reverse(r.3)));
    println!("Lengths include tracks, arcs and via barrels between the layers used.");
    println!();
    println!(
        "{:<30} {:>9} {:>9} {:>8} {:>7}  Status",
        "Pair", "P (mil)", "N (mil)", "Skew", "Vias"
    );
    let (mut over, mut open) = (0, 0);
    for (p, pos, neg, skew, done) in &rows {
        let status = if !done {
            open += 1;
            match (
                pos.routed_length.0 == 0 && neg.routed_length.0 == 0,
                pos.is_complete(),
                neg.is_complete(),
            ) {
                (true, _, _) => "not routed".to_string(),
                (_, false, false) => "P and N open".into(),
                (_, false, true) => "P open".into(),
                _ => "N open".into(),
            }
        } else if *skew > limit {
            over += 1;
            "OVER".into()
        } else {
            "ok".into()
        };
        println!(
            "{:<30} {:>9.1} {:>9.1} {:>8.1} {:>3}/{:<3}  {status}",
            clip(&p.name, 30),
            pos.total_length().mil(),
            neg.total_length().mil(),
            skew.mil(),
            pos.vias,
            neg.vias
        );
    }
    let done = rows.len() - open;
    println!();
    println!(
        "{} pairs: {} fully routed ({} within {:.1} mil, {} over), {} open or not routed",
        rows.len(),
        done,
        done - over,
        limit.mil(),
        over,
        open
    );
    Ok(())
}

/// The edge launch of `key=value`s: the board first, then the line's width
/// (50 ohm unless given), then the steps.
fn edge_launch(kv: &[(&str, &str)]) -> Result<trace_core::edgelaunch::EdgeLaunch, String> {
    let mut e = trace_core::edgelaunch::EdgeLaunch::default();
    let step = |k: &str| k.len() == 2 && k.as_bytes()[1].is_ascii_digit();
    let put = |e: &mut trace_core::edgelaunch::EdgeLaunch, k: &str, v: &str| {
        let x: f64 = v.parse().map_err(|_| format!("{k}: {v} is not a number"))?;
        if e.set(k, x) {
            Ok(())
        } else {
            Err(format!(
                "edge launch: unknown key {k} (keys: {}, and w1 g1 l1 w2 ... of its steps)",
                trace_core::edgelaunch::EdgeLaunch::KEYS
                    .map(|k| k.0)
                    .join(", ")
            ))
        }
    };
    for (k, v) in kv.iter().filter(|(k, _)| !step(k) && *k != "steps") {
        put(&mut e, k, v)?;
    }
    if !kv.iter().any(|(k, _)| *k == "w") {
        e.w = e.line_width(50.0);
    }
    let n = (kv.iter().find(|(k, _)| *k == "steps")).map_or("3", |(_, v)| *v);
    put(&mut e, "steps", n)?;
    for (k, v) in kv.iter().filter(|(k, _)| step(k)) {
        put(&mut e, k, v)?;
    }
    Ok(e)
}

/// One `key=value` of a launch's search.
fn plan_option(plan: &mut trace_core::edgelaunch::Plan, k: &str, v: &str) -> Res {
    use trace_core::optimize::Method;
    let num = |k: &str, v: &str| -> Result<f64, String> {
        v.parse().map_err(|_| format!("{k}: {v} is not a number"))
    };
    match k {
        "band" => {
            let (x, y) = v.split_once(':').ok_or("band=LO:HI (GHz)")?;
            (plan.goals[0].lo, plan.goals[0].hi) = (num(k, x)?, num(k, y)?);
        }
        "goal" => plan.goals[0].db = -num(k, v)?.abs(),
        "budget" => plan.budget = num(k, v)? as usize,
        "maxdof" => plan.unknowns = num(k, v)? as usize,
        "order" => match v {
            "1" | "2" => plan.order = num(k, v)? as usize,
            _ => return Err("order: 1 or 2".into()),
        },
        "seed" => plan.seed = num(k, v)? as u64,
        "method" => {
            plan.method = Method::parse(v).ok_or("method: bo, nm, cmaes, ga, pso or pattern")?
        }
        _ => {
            plan.vary.iter_mut().for_each(|x| x.on = false);
            for item in v.split(',') {
                let p: Vec<&str> = item.split(':').collect();
                let x = (plan.vary.iter_mut())
                    .find(|x| x.key == p[0])
                    .ok_or_else(|| format!("vary: no {}", p[0]))?;
                x.on = true;
                if p.len() >= 3 {
                    (x.lo, x.hi) = (num(k, p[1])?, num(k, p[2])?);
                }
                if p.len() > 3 {
                    x.step = num(k, p[3])?;
                }
            }
        }
    }
    Ok(())
}

/// trace optimize launch band=LO:HI [goal=] [vary=...] [KEY=mm ...]: an
/// edge SMA's matching section, solved with its connector.
fn optimize_launch(rest: &[&str]) -> Res {
    use trace_core::edgelaunch::{self, Plan, Trial};
    let mut own = Vec::new();
    let mut opts = Vec::new();
    for a in rest {
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("expected key=value, got {a}"))?;
        if [
            "band", "goal", "budget", "maxdof", "order", "seed", "method", "vary",
        ]
        .contains(&k)
        {
            opts.push((k, v));
        } else {
            own.push((k, v));
        }
    }
    let e = edge_launch(&own)?;
    let mut plan = Plan::new(&e, 0.5, 10.0);
    for (k, v) in opts {
        plan_option(&mut plan, k, v)?;
    }
    let text = |t: &edgelaunch::EdgeLaunch| {
        (t.steps.iter().enumerate())
            .map(|(i, s)| {
                let i = i + 1;
                format!("w{i}={:.2} g{i}={:.2} l{i}={:.2}", s.w, s.g, s.l)
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    println!(
        "line {:.3} mm, gap {:.3}, on {:.3} mm; S11 at or below {} dB over {}-{} GHz",
        e.w, e.g, e.h, plan.goals[0].db, plan.goals[0].lo, plan.goals[0].hi
    );
    let mut n = 0;
    let mut on = |t: &Trial| {
        match (&t.fit, &t.error) {
            (Some(f), _) => println!(
                "{n:3} {}: worst S11 {:.2} dB ({:.0} s)",
                text(&t.launch),
                f.worst[0],
                t.secs
            ),
            (_, x) => println!(
                "{n:3} {}: {}",
                text(&t.launch),
                x.as_deref().unwrap_or("no result")
            ),
        }
        n += 1;
    };
    let go = |m: &str| {
        if !m.is_empty() {
            eprintln!("  {m}");
        }
        true
    };
    match edgelaunch::run(&e, &plan, &go, &mut on)? {
        None => println!("nothing beat the launch as given"),
        Some(b) => {
            let worst = |t: &Trial| t.fit.as_ref().map_or(0.0, |f| f.worst[0]);
            println!("best: {}", text(&b.best.launch));
            println!(
                "on a finer mesh: worst S11 {:.2} dB, {:.2} as given",
                worst(&b.best),
                worst(&b.given)
            );
            println!("  GHz     S11 given   S11 best   S21 given   S21 best (dB)");
            for (p, q) in b.given.curve.iter().zip(&b.best.curve) {
                println!(
                    "  {:6.2}  {:8.2}  {:8.2}  {:8.2}  {:8.2}",
                    p[0], p[1], q[1], p[2], q[2]
                );
            }
        }
    }
    Ok(())
}

/// trace optimize pad <board> REF.PAD band=LO:HI ...: see `padopt`.
fn optimize_pad(file: &str, which: &str, rest: &[&str]) -> Res {
    use trace_core::optimize::Method;
    use trace_core::padopt::{self, Design, PadJob, Plan, Trial};
    let b = board(file)?;
    let (part, name) = which
        .rsplit_once('.')
        .ok_or("which pad: REF.PAD, such as J1.1")?;
    let ci = (b.components.iter())
        .position(|c| c.designator.eq_ignore_ascii_case(part))
        .ok_or_else(|| format!("no part {part}"))?;
    let pi = (b.geometry.pads.iter())
        .position(|p| p.component == Some(ci as u32) && p.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("{part} has no pad {name}"))?;
    let job = PadJob::new(&b, pi)?;
    let (mut lo, mut hi) = (0.0, 0.0);
    let num = |k: &str, v: &str| -> Result<f64, String> {
        v.parse().map_err(|_| format!("{k}: {v} is not a number"))
    };
    let mut plan = Plan::new(&job, &b, 0.1, 6.0);
    let (mut tried, mut out) = (None, None);
    for a in rest {
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("expected key=value, got {a}"))?;
        match k {
            "band" => {
                let (x, y) = v.split_once(':').ok_or("band=LO:HI (GHz)")?;
                (lo, hi) = (num(k, x)?, num(k, y)?);
            }
            "goal" => plan.goals[0].db = -num(k, v)?.abs(),
            "budget" => plan.budget = num(k, v)? as usize,
            "maxdof" => plan.unknowns = num(k, v)? as usize,
            "order" => match v {
                "1" | "2" => plan.order = num(k, v)? as usize,
                _ => return Err("order: 1 or 2".into()),
            },
            "seed" => plan.seed = num(k, v)? as u64,
            "method" => {
                plan.method = Method::parse(v).ok_or("method: bo, nm, cmaes, ga, pso or pattern")?
            }
            "vary" => {
                plan.vary.iter_mut().for_each(|x| x.on = false);
                for item in v.split(',') {
                    let p: Vec<&str> = item.split(':').collect();
                    let x = (plan.vary.iter_mut())
                        .find(|x| x.key == p[0])
                        .ok_or_else(|| {
                            format!("vary: no {} here (keys: {})", p[0], Design::KEYS.join(", "))
                        })?;
                    x.on = true;
                    if p.len() >= 3 {
                        (x.lo, x.hi) = (num(k, p[1])?, num(k, p[2])?);
                    }
                    if p.len() > 3 {
                        x.step = num(k, p[3])?;
                    }
                }
            }
            "try" => {
                let mut d = job.now;
                let mut vias = false;
                for item in v.split(',') {
                    let (q, x) = item.split_once(':').ok_or("try=KEY:VALUE,...")?;
                    if !d.set(q, num(k, x)?) {
                        return Err(
                            format!("try: no key {q} (keys: {})", Design::KEYS.join(", ")).into(),
                        );
                    }
                    vias |= q == "via";
                }
                if !vias {
                    job.leave_vias(&mut d);
                }
                tried = Some(d);
            }
            "out" => out = Some(v),
            _ => return Err(format!("unknown key {k}").into()),
        }
    }
    if hi <= lo || lo <= 0.0 {
        return Err("give band=LO:HI (GHz)".into());
    }
    (plan.goals[0].lo, plan.goals[0].hi) = (lo, hi);
    let text = |d: &Design| {
        (job.keys().iter())
            .map(|k| format!("{k}={:.1}", d.get(k).unwrap_or(0.0)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    println!("{}", job.about());
    println!(
        "{which}: {} (mil), S11 at or below {} dB over {lo}-{hi} GHz",
        text(&job.now),
        plan.goals[0].db
    );
    let mut n = 0;
    let mut on = |t: &Trial| {
        let what = match &t.design {
            None => "as drawn".to_string(),
            Some(d) => {
                n += 1;
                format!("{n:3} {}", text(d))
            }
        };
        match (&t.fit, &t.error) {
            (Some(f), _) => println!("{what}: worst S11 {:.2} dB ({:.0} s)", f.worst[0], t.secs),
            (_, e) => println!("{what}: {}", e.as_deref().unwrap_or("no result")),
        }
    };
    let go = |m: &str| {
        if !m.is_empty() {
            eprintln!("  {m}");
        }
        true
    };
    let best = if let Some(d) = tried {
        let ts = padopt::solve_both(&b, &job, &plan, d, &go);
        for t in &ts {
            on(t);
        }
        println!("  GHz     as drawn   this design (S11, dB)");
        for (p, q) in ts[0].curve.iter().zip(&ts[1].curve) {
            println!("  {:6.2}  {:8.2}  {:8.2}", p.0, p.1, q.1);
        }
        ts[1].fit.is_some().then_some(d)
    } else {
        println!(
            "varying {} with {}, {} solves at most",
            (plan.vary.iter().filter(|v| v.on))
                .map(|v| format!("{} {}-{}", v.key, v.lo, v.hi))
                .collect::<Vec<_>>()
                .join(", "),
            plan.method.name(),
            plan.budget
        );
        let o = padopt::run(&b, &job, &plan, &go, &mut on)?;
        match &o.best {
            Some((d, f)) => println!("best: {}: worst S11 {:.2} dB", text(d), f.worst[0]),
            None => println!("nothing beat the pad as drawn"),
        }
        o.best.map(|b| b.0)
    };
    let Some(d) = best else {
        return Ok(());
    };
    for w in job.warnings(&b, &d) {
        println!("Note: {w}");
    }
    if let Some(out) = out {
        let edits = job.edits(&b, &d)?;
        save_edits(b, edits, out)?;
        println!("saved {out}");
    }
    Ok(())
}

/// trace optimize antenna KIND f=GHZ band=LO:HI vary=KEY:LO:HI[:STEP],...
/// [method=bo|nm|cmaes|ga|pso|pattern] [budget=N] [two=1] [maxdof=N]
/// [seed=N] [KEY=mm ...]: maximises the worst return loss over the band
/// (plus a fifth of its mean); two=1 rewards two resonances in the band.
fn optimize_antenna(kind: &str, rest: &[&str]) -> Result<(), String> {
    use trace_core::antenna::Antenna;
    use trace_core::optimize::{self, Method, Space};
    let mut kv: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for a in rest {
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("expected key=value, got {a}"))?;
        kv.insert(k, v);
    }
    let num = |k: &str, d: f64| -> Result<f64, String> {
        kv.get(k)
            .map(|v| v.parse::<f64>().map_err(|_| format!("{k}: not a number")))
            .unwrap_or(Ok(d))
    };
    let f0 = kv
        .get("f")
        .ok_or("give f=GHZ, the design frequency")?
        .parse::<f64>()
        .map_err(|_| "f: not a number")?;
    let band: Vec<f64> = kv
        .get("band")
        .map(|b| b.split(':').filter_map(|x| x.parse().ok()).collect())
        .unwrap_or_else(|| vec![f0 * 0.97, f0 * 1.03]);
    if band.len() != 2 || band[1] <= band[0] {
        return Err("band=LO:HI (GHz)".into());
    }
    let mut ant = Antenna::new(
        kind,
        f0,
        num("er", 4.4)?,
        num("tand", 0.02)?,
        num("h", 1.6)?,
    )
    .ok_or_else(|| {
        format!(
            "unknown antenna {kind} (kinds: {})",
            Antenna::KINDS.join(", ")
        )
    })?;
    const OWN: [&str; 10] = [
        "f", "band", "vary", "method", "budget", "two", "maxdof", "seed", "passes", "order",
    ];
    for (k, v) in &kv {
        if OWN.contains(k) {
            continue;
        }
        let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
        if !ant.set(k, x) {
            return Err(format!(
                "{kind}: unknown key {k} (keys: {})",
                ant.keys().join(", ")
            ));
        }
    }
    let mut space = Space {
        names: Vec::new(),
        lo: Vec::new(),
        hi: Vec::new(),
        step: Vec::new(),
    };
    for item in kv
        .get("vary")
        .ok_or("vary=KEY:LO:HI[:STEP],... (mm)")?
        .split(',')
    {
        let p: Vec<&str> = item.split(':').collect();
        if p.len() < 3 || ant.get(p[0]).is_none() {
            return Err(format!(
                "vary: KEY:LO:HI[:STEP] with a key of {kind}, not {item}"
            ));
        }
        let v = |s: &str| {
            s.parse::<f64>()
                .map_err(|_| format!("vary: {s} is not a number"))
        };
        space.names.push(p[0].to_string());
        space.lo.push(v(p[1])?);
        space.hi.push(v(p[2])?);
        space.step.push(if p.len() > 3 { v(p[3])? } else { 0.1 });
    }
    let method = Method::parse(kv.get("method").copied().unwrap_or("bo"))
        .ok_or("method: bo, nm, cmaes, ga, pso or pattern")?;
    let budget = num("budget", 30.0)? as usize;
    let two = num("two", 0.0)? != 0.0;
    let (blo, bhi) = (band[0], band[1]);
    let sweep = trace_core::antenna::band_sweep(blo, bhi);
    let (n, s0, s1) = (sweep.len(), sweep[0], sweep[sweep.len() - 1]);
    let setup = trace_core::fem3d::Setup {
        f_adapt: (blo + bhi) / 2.0,
        sweep,
        z_ref: Some(ant.z_port()),
        max_unknowns: num("maxdof", 350_000.0)? as usize,
        max_passes: num("passes", 10.0)? as usize,
        // order=1: first-order elements, a finer mesh for the same
        // unknowns; the stacked patch's SMA converges only so.
        order: match num("order", 2.0)? as usize {
            1 => 1,
            2 => 2,
            _ => return Err("order: 1 or 2".into()),
        },
        ..trace_core::fem3d::Setup::default()
    };
    let start: Vec<f64> = space
        .names
        .iter()
        .map(|k| ant.get(k).unwrap_or(0.0))
        .collect();
    println!(
        "{kind}: {}\noptimising {} over {blo}-{bhi} GHz with {} ({} solves at most{})",
        ant.describe(),
        space.names.join(", "),
        method.name(),
        budget,
        if two { ", two resonances wanted" } else { "" }
    );
    let base = ant;
    let mut count = 0;
    let mut objective = |p: &[f64]| -> Option<f64> {
        count += 1;
        let mut a = base;
        for (k, v) in space.names.iter().zip(p) {
            a.set(k, *v);
        }
        let dims = space
            .names
            .iter()
            .zip(p)
            .map(|(k, v)| format!("{k}={v:.2}"))
            .collect::<Vec<_>>()
            .join(" ");
        let t0 = std::time::Instant::now();
        let out = a
            .model()
            .and_then(|m| trace_core::fem3d::solve(&m, &setup, |_| true));
        let r = match out {
            Ok(r) => r,
            Err(e) => {
                println!("{count:3} {dims}: {e}");
                return Some(-50.0);
            }
        };
        let Some(sc) = trace_core::antenna::band_score(&r, blo, bhi, two) else {
            return Some(-50.0);
        };
        let y = sc.value;
        println!(
            "{count:3} {dims}: worst {:.2} dB, mean {:.2} dB, resonances [{}], objective {y:.2} ({:.0} s)",
            sc.worst,
            sc.mean,
            sc.resonances
                .iter()
                .map(|q| format!("{:.3} GHz {:.0} dB", q.0, q.1))
                .collect::<Vec<_>>()
                .join(", "),
            t0.elapsed().as_secs_f64()
        );
        Some(y)
    };
    let o = optimize::run(
        method,
        &space,
        Some(&start),
        &[],
        budget,
        num("seed", 11.0)? as u64,
        &mut objective,
    );
    let best = space
        .names
        .iter()
        .zip(&o.best.params)
        .map(|(k, v)| format!("{k}={v:.2}"))
        .collect::<Vec<_>>()
        .join(" ");
    println!(
        "best after {} solves: {best} (objective {:.2})\nsee it: trace fem antenna {kind} f={f0} {best} sweep={:.3}:{:.3}:{n} farfield=ff.csv ff_html=ff.html -o best.s1p",
        o.history.len(),
        o.best.value,
        s0,
        s1
    );
    Ok(())
}

fn fem(kind: &str, rest: &[&str]) -> Res {
    // trace fem antenna KIND key=value...
    if kind == "antenna" {
        let Some((k, r)) = rest.split_first() else {
            return Err(format!(
                "trace fem antenna KIND f=GHZ [key=value...] (kinds: {})",
                trace_core::antenna::Antenna::KINDS.join(", ")
            )
            .into());
        };
        return fem_run(&format!("antenna:{k}"), r).map_err(|e| e.into());
    }
    fem_run(kind, rest).map_err(|e| e.into())
}

/// What a connector's signal or pair sends back and passes on.
fn seen_told(v: &trace_core::pinfield::Seen, csv: Option<&str>) -> Result<(), String> {
    println!("delay {:.1} ps at {} GHz", v.delay(), v.f[0]);
    for (n, s, l, fall) in [
        ("3 dB lost", &v.on, -3.0, true),
        ("10 dB sent back", &v.back, -10.0, false),
    ] {
        match v.past(s, l, fall) {
            Some(f) => println!("{n} from {f:.2} GHz"),
            None => println!("{n}: nowhere in the sweep"),
        }
    }
    if let Some(p) = csv {
        std::fs::write(p, v.csv()).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
    }
    Ok(())
}

/// `BOARD:PART:P,N`: that pair's way into that board.
fn breakout_of(v: &str) -> Result<trace_core::onboard::Breakout, String> {
    let bad = || format!("{v}: BOARD:PART:P,N");
    let (rest, pins) = v.rsplit_once(':').ok_or_else(bad)?;
    let (file, part) = rest.rsplit_once(':').ok_or_else(bad)?;
    let (p, n) = pins.split_once(',').ok_or_else(bad)?;
    let Design::Board(b) = load(file).map_err(|e| e.to_string())? else {
        return Err(format!("{file} is not a board"));
    };
    trace_core::onboard::Breakout::read(&b, part, [p, n])
}

/// The pair's vias by calculation beside what 3D said, in 100 ohm.
fn breakout_told(
    b: &trace_core::onboard::Breakout,
    r: &trace_core::fem3d::Solution,
) -> Result<(), String> {
    let calc = b.told_3d(&r.f)?;
    println!("    GHz   back 3D  calc     on 3D   calc    turn 3D  calc");
    for ((f, s), c) in r.f.iter().zip(&r.s).zip(&calc) {
        let odd = |at: &dyn Fn(usize, usize) -> trace_core::fem3d::c64, i: usize, j: usize| {
            (at(i, j) - at(i, j + 2) - at(i + 2, j) + at(i + 2, j + 2)) * 0.5
        };
        let solved = |i: usize, j: usize| s[4 * i + j];
        let told = |i: usize, j: usize| c[i][j];
        let (b3, o3) = (odd(&solved, 0, 0), odd(&solved, 1, 0));
        let (bc, oc) = (odd(&told, 0, 0), odd(&told, 1, 0));
        let db = |v: trace_core::fem3d::c64| 20.0 * v.norm().log10();
        println!(
            "{f:7.2} {:8.2} {:6.2} {:8.2} {:6.2} {:9.1} {:6.1}",
            db(b3),
            db(bc),
            db(o3),
            db(oc),
            o3.arg().to_degrees(),
            oc.arg().to_degrees()
        );
    }
    Ok(())
}

/// A pin-field connector's solution out of a file, with the boards it joins:
/// `seam=BOARD:PART:P,N` and `seaf=`; `eye=Gb/s`.
fn on_boards(
    c: &trace_core::pinfield::PinField,
    from: &str,
    kv: &std::collections::HashMap<&str, &str>,
    out: Option<&str>,
) -> Result<(), String> {
    use trace_core::fem3d::{c64, Solution};
    c.check()?;
    let t = trace_core::touchstone::read(Path::new(from))?;
    let s = (t.s.iter())
        .map(|s| s.iter().map(|v| c64::new(v.re, v.im)).collect())
        .collect();
    let names = c.ports().iter().map(|p| c.name(p)).collect();
    let mut r = Solution::from_s(names, t.f.clone(), s);
    let board = |k: &str| -> Result<Option<trace_core::onboard::Breakout>, String> {
        let Some(v) = kv.get(k) else {
            return Ok(None);
        };
        let mut b = breakout_of(v)?;
        // (Their own solve, by Trace or HFSS: `fem breakout`'s ports.)
        if let Some(p) = kv.get(format!("{k}3d").as_str()) {
            let t = trace_core::touchstone::read(Path::new(p))?;
            let s = (t.s.iter())
                .map(|s| {
                    s.chunks(t.ports)
                        .map(|r| r.iter().map(|v| c64::new(v.re, v.im)).collect())
                        .collect()
                })
                .collect();
            b.take(t.f.clone(), s)?;
        }
        println!("{k}: {}", b.told());
        Ok(Some(b))
    };
    let (seam, seaf) = (board("seam")?, board("seaf")?);
    if let Some(p) = kv.get("html") {
        let m = trace_core::onboard::picture(c, seam.as_ref(), seaf.as_ref())?;
        let t = trace_core::view3d::html(&m, "Connector on its boards");
        std::fs::write(p, t).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
    }
    if seam.is_some() || seaf.is_some() {
        r = trace_core::onboard::join(c, &r, seam.as_ref(), seaf.as_ref())?;
    }
    let seen = c.seen(&r)?;
    let db = |v: &c64| 20.0 * v.norm().log10();
    println!("{:>8} {:>8} {:>8} {:>8}", "GHz", "back", "on", "back 2");
    for (k, f) in seen.f.iter().enumerate() {
        println!(
            "{f:8.2} {:8.2} {:8.2} {:8.2}",
            db(&seen.back[k]),
            db(&seen.on[k]),
            db(&seen.back2[k])
        );
    }
    seen_told(&seen, kv.get("csv").copied())?;
    if let Some(g) = kv.get("eye") {
        let g: f64 = g.parse().map_err(|_| "eye: not a rate in Gb/s")?;
        let ch = trace_core::channel::Channel::of(&seen, "pair", 100.0)?;
        let e = ch.eye(g, &trace_core::eye::EyeSetup::default(), true)?;
        println!(
            "eye at {g} Gb/s: {:.0} % open, {:.1} ps wide of {:.1}, jitter {:.1} ps",
            100.0 * e.height / e.amplitude,
            e.width_ps,
            e.ui_ps,
            e.jitter_ps
        );
    }
    if let Some(o) = out {
        std::fs::write(o, r.touchstone()).map_err(|e| format!("{o}: {e}"))?;
        println!("wrote {o}");
    }
    Ok(())
}

/// A backplane header's solution, on its board if there is one.
fn wafers_told(
    c: &trace_core::backplane::Backplane,
    board: Option<&trace_core::underboard::Under>,
    mut r: trace_core::fem3d::Solution,
    kv: &std::collections::HashMap<&str, &str>,
    out: Option<&str>,
) -> Result<(), String> {
    let pair = kv.get("look").map_or(c.middle(), |p| p.to_string());
    if let Some(p) = kv.get("delays") {
        let mut t = String::from("pin,ps\n");
        for (n, ps) in c.delays(&r)? {
            t += &format!("{n},{ps:.2}\n");
        }
        print!("{t}");
        std::fs::write(p, t).map_err(|e| format!("{p}: {e}"))?;
    }
    if let Some(u) = board {
        let mut u = u.clone();
        // (best=GHz: the antipad for up to there.)
        if let Some(g) = kv.get("best") {
            let g = g.parse().map_err(|_| "best: not a frequency in GHz")?;
            let (b, tried) = u.best(c, &r, g, 0.7)?;
            for (a, v) in tried {
                println!("antipad {a:.2} mm: {v:.2} dB passed on in the mean");
            }
            u = b;
        }
        println!(
            "board: {} layers, {} mm; traces on layer {}, {:.2} mm of barrel under them; antipad {} mm{}",
            u.layers,
            u.thick,
            u.on,
            u.hangs(),
            u.antipad,
            if u.oval { ", one a pair" } else { "" }
        );
        r = u.join(c, &r)?;
    }
    println!("pair {pair}, in 100 ohm:");
    seen_told(&c.seen(&r, &pair)?, kv.get("csv").copied())?;
    if let Some(o) = out {
        std::fs::write(o, r.touchstone()).map_err(|e| format!("{o}: {e}"))?;
        println!("wrote {o}");
    }
    Ok(())
}

fn fem_run(kind: &str, rest: &[&str]) -> Result<(), String> {
    use trace_core::fem3d;
    let mut kv: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    let mut out = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if *a == "-o" {
            out = it.next().copied();
        } else if let Some((k, v)) = a.split_once('=') {
            kv.insert(k, v);
        } else {
            return Err(format!("expected key=value, got {a}"));
        }
    }
    let num = |k: &str, d: f64| -> Result<f64, String> {
        kv.get(k)
            .map(|v| v.parse::<f64>().map_err(|_| format!("{k}: not a number")))
            .unwrap_or(Ok(d))
    };
    // The parametric antenna, for hfss= with vary= (HFSS design variables).
    let mut ant_vary: Option<trace_core::antenna::Antenna> = None;
    let mut pins: Option<trace_core::pinfield::PinField> = None;
    let mut vias: Option<trace_core::onboard::Breakout> = None;
    let mut wafers: Option<trace_core::backplane::Backplane> = None;
    let mut board: Option<trace_core::underboard::Under> = None;
    let ant_pml = !kv.contains_key("pml") && !kv.contains_key("shrink");
    let mut model = match kind {
        "waveguide" => {
            let slab = match kv.get("slab") {
                Some(v) => Some((
                    num("er", 2.2)?,
                    v.parse::<f64>().map_err(|_| "slab: not a number")?,
                )),
                None => None,
            };
            fem3d::waveguide(num("a", 22.86)?, num("b", 10.16)?, num("len", 20.0)?, slab)
        }
        "microstrip" | "stripline" | "cpw" | "cpwg" => {
            let k = match kind {
                "microstrip" => fem3d::LineKind::Microstrip,
                "stripline" => fem3d::LineKind::Stripline,
                "cpw" => fem3d::LineKind::Cpw,
                _ => fem3d::LineKind::Cpwg,
            };
            let gap = num("g", 5.0)?;
            fem3d::line_spec(&fem3d::LineSpec {
                kind: k,
                w: num("w", 10.0)?,
                h: num("h", 5.0)?,
                er: num("er", 4.0)?,
                tand: num("tand", 0.0)?,
                len: num("len", 300.0)?,
                gap,
                // s=SPACING: an edge-coupled pair (differential Z0).
                pair: match kv.get("s") {
                    Some(v) => Some(v.parse::<f64>().map_err(|_| "s: not a number")?),
                    None => None,
                },
            })
        }
        // The benchmarks' own models (trace bench): stub, iris, via, yagi.
        // Buildable 28 GHz patches (untuned): pcb, probe, air.
        k if k.starts_with("patch28_") => trace_core::bench::patch28_built(&k["patch28_".len()..])
            .ok_or("patch28_pcb, patch28_probe or patch28_air")?,
        "rhcp_wp" => trace_core::bench::patch_rhcp_waveport(),
        // Public HFSS projects (fernandodeory): the FR4 inset patch and the
        // wire dipole (dipole=LEN mm overall, 56.825 tuned).
        "patch_fr4" => trace_core::bench::patch_fr4(),
        "dipole" => trace_core::bench::dipole(num("len", 56.825)?),
        // patch245 seen through a feed ext mm longer, de-embedded back.
        "patch245" if kv.contains_key("ext") => trace_core::bench::patch245_ext(num("ext", 0.0)?),
        "stub" | "iris" | "via" | "yagi" | "msline" | "patch28" | "rhcp" | "patch5"
        | "patch245" => {
            trace_core::bench::cases()
                .into_iter()
                .find(|c| c.name == kind)
                .ok_or("no such benchmark")?
                .model
        }
        "crossover" => {
            // An X2AS-class SMT crossover on its test board; dimensions in
            // mm by name (trace_core::crossover::Crossover::KEYS).
            const GENERIC: &[&str] = &[
                "f",
                "sweep",
                "zref",
                "ds",
                "passes",
                "maxdof",
                "hfss",
                "ref",
                "order",
                "lambda",
                "interp",
                "refine",
                "fill",
                "openems",
                "fields",
                "fields_hfss",
                "farfield",
                "ff_step",
                "ff_ref",
                "ff_kind",
                "ff_f",
                "ff_html",
                "ff_svg",
                "pml",
                "shrink",
                "wideband",
                "array",
                "dx",
                "dy",
                "steer",
                "taper",
            ];
            let mut c = trace_core::crossover::Crossover::default();
            for (k, v) in &kv {
                if GENERIC.contains(k) {
                    continue;
                }
                let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
                if !c.set(k, x) {
                    return Err(format!(
                        "crossover: unknown key {k} (keys: {})",
                        trace_core::crossover::Crossover::KEYS.join(", ")
                    ));
                }
            }
            c.model()?
        }
        "sma_top" => {
            // A top-mount edge SMA launch onto CPWG (SV 2921-61493 by
            // default); keys trace_core::launch::SmaTop::KEYS (w g h in
            // mil, the rest mm).
            const GENERIC: &[&str] = &[
                "f",
                "sweep",
                "zref",
                "ds",
                "passes",
                "maxdof",
                "hfss",
                "ref",
                "order",
                "lambda",
                "interp",
                "refine",
                "fill",
                "openems",
                "fields",
                "fields_hfss",
                "farfield",
                "ff_step",
                "ff_ref",
                "ff_kind",
                "ff_f",
                "ff_html",
                "ff_svg",
                "pml",
                "shrink",
                "wideband",
                "array",
                "dx",
                "dy",
                "steer",
                "taper",
            ];
            let mut c = trace_core::launch::SmaTop::default();
            for (k, v) in &kv {
                if GENERIC.contains(k) {
                    continue;
                }
                let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
                if !c.set(k, x) {
                    return Err(format!(
                        "sma_top: unknown key {k} (keys: {})",
                        trace_core::launch::SmaTop::KEYS.join(", ")
                    ));
                }
            }
            c.model()?
        }
        "sma_via" => {
            // An SMA on the top, a plated hole to a buried line; mm, keys
            // trace_core::viasma::ViaSma::KEYS.
            const GENERIC: &[&str] = &[
                "f",
                "sweep",
                "zref",
                "ds",
                "passes",
                "maxdof",
                "hfss",
                "ref",
                "order",
                "lambda",
                "interp",
                "refine",
                "fill",
                "openems",
                "fields",
                "fields_hfss",
                "farfield",
                "ff_step",
                "ff_ref",
                "ff_kind",
                "ff_f",
                "ff_html",
                "ff_svg",
                "pml",
                "shrink",
                "wideband",
                "array",
                "dx",
                "dy",
                "steer",
                "taper",
            ];
            let mut c = trace_core::viasma::ViaSma::default();
            for (k, v) in &kv {
                if GENERIC.contains(k) {
                    continue;
                }
                let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
                if !c.set(k, x) {
                    return Err(format!(
                        "sma_via: unknown key {k} (keys: {})",
                        trace_core::viasma::ViaSma::KEYS.join(", ")
                    ));
                }
            }
            c.model()?
        }
        "pin_field" => {
            // A mated pin-field connector (Samtec SEAM8 with SEAF8); mm,
            // keys trace_core::pinfield::PinField::KEYS and map=se:4x3.
            const GENERIC: &[&str] = &[
                "f", "sweep", "zref", "ds", "passes", "maxdof", "hfss", "order", "lambda",
                "interp", "refine", "fill", "fields", "farfield", "pml", "shrink", "wideband",
                "ports", "csv", "map", "from", "seam", "seaf", "seam3d", "seaf3d", "eye", "html",
            ];
            // (pitch=1.27: SEAM and SEAF, FMC+.)
            let mut c = match kv.get("pitch") {
                Some(&"1.27") => trace_core::pinfield::PinField::searay(
                    trace_core::pinfield::PinField::default().map,
                ),
                _ => trace_core::pinfield::PinField::default(),
            };
            if let Some(m) = kv.get("map") {
                c.read_map(m)?;
            }
            for (k, v) in &kv {
                if GENERIC.contains(k) {
                    continue;
                }
                let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
                if !c.set(k, x) {
                    return Err(format!(
                        "pin_field: unknown key {k} (keys: map, {})",
                        trace_core::pinfield::PinField::KEYS.join(", ")
                    ));
                }
            }
            // Solved before: the boards it stands on joined to it.
            if let Some(p) = kv.get("from") {
                return on_boards(&c, p, &kv, out);
            }
            let m = c.model()?;
            for (i, p) in c.ports().iter().enumerate() {
                println!("port {}: {}", i + 1, c.name(p));
            }
            pins = Some(c);
            m
        }
        "breakout" => {
            // A pair's vias under a connector, off a board: on=BOARD:PART:P,N,
            // upto=layer for a thinner piece of it.
            let b = breakout_of(kv.get("on").ok_or("breakout: on=BOARD:PART:P,N")?)?;
            let b = match kv.get("upto") {
                Some(_) => b.upto(num("upto", 0.0)? as usize)?,
                None => b,
            };
            println!("{}", b.told());
            let m = b.model()?;
            vias = Some(b);
            m
        }
        "backplane" => {
            // A right-angle backplane header (Samtec EBTM-4, ExaMAX); mm,
            // keys trace_core::backplane::Backplane::KEYS.
            const GENERIC: &[&str] = &[
                "f", "sweep", "zref", "ds", "passes", "maxdof", "hfss", "order", "lambda",
                "interp", "refine", "fill", "fields", "farfield", "pml", "shrink", "wideband",
                "ports", "csv", "look", "under", "from", "best", "delays",
            ];
            let mut c = trace_core::backplane::Backplane::default();
            let mut u = trace_core::underboard::Under::default();
            for (k, v) in &kv {
                let x = || v.parse().map_err(|_| format!("{k}: not a number"));
                if !GENERIC.contains(k) && !c.set(k, x()?) && !u.set(k, x()?) {
                    return Err(format!(
                        "backplane: unknown key {k} (keys: {}; of the board under it: {})",
                        trace_core::backplane::Backplane::KEYS.join(", "),
                        trace_core::underboard::Under::KEYS.join(", ")
                    ));
                }
            }
            if kv.get("under").is_some_and(|v| *v != "0") {
                board = Some(u);
            }
            // Solved before: no need to again.
            if let Some(p) = kv.get("from") {
                let t = trace_core::touchstone::read(std::path::Path::new(p))?;
                let r = trace_core::fem3d::Solution::from_s(
                    c.ports().iter().map(|p| p.name()).collect(),
                    t.f.clone(),
                    (t.s.iter())
                        .map(|s| {
                            s.iter()
                                .map(|v| trace_core::fem3d::c64::new(v.re, v.im))
                                .collect()
                        })
                        .collect(),
                );
                return wafers_told(&c, board.as_ref(), r, &kv, out);
            }
            let m = c.model()?;
            for (i, p) in c.ports().iter().enumerate() {
                println!("port {}: {}", i + 1, p.name());
            }
            wafers = Some(c);
            m
        }
        "edge_launch" => {
            // An edge SMA on CPWG with a stepped matching section; keys
            // trace_core::edgelaunch::EdgeLaunch::KEYS and w1 g1 l1 w2 ...
            // (mm). whole=1: the connector's outside too.
            const GENERIC: &[&str] = &[
                "f",
                "sweep",
                "zref",
                "ds",
                "passes",
                "maxdof",
                "hfss",
                "ref",
                "order",
                "lambda",
                "interp",
                "refine",
                "fill",
                "openems",
                "fields",
                "fields_hfss",
                "farfield",
                "ff_step",
                "ff_ref",
                "ff_kind",
                "ff_f",
                "ff_html",
                "ff_svg",
                "pml",
                "shrink",
                "wideband",
                "array",
                "dx",
                "dy",
                "steer",
                "taper",
                "whole",
            ];
            if num("whole", 0.0)? == 0.0 {
                println!("half the launch (its middle is a magnetic wall): 100 ohm here is 50");
            }
            let kv2: Vec<(&str, &str)> = (kv.iter())
                .filter(|(k, _)| !GENERIC.contains(*k))
                .map(|(k, v)| (*k, *v))
                .collect();
            edge_launch(&kv2)?.model(num("whole", 0.0)? > 0.0)?
        }
        "stacked_patch" => {
            // A probe-fed (SMA) patch with a parasitic over it; dimensions
            // in mm by name (trace_core::antenna::StackedPatch::KEYS),
            // starting from the formulas for band=LO:HI GHz.
            const GENERIC: &[&str] = &[
                "f",
                "sweep",
                "zref",
                "ds",
                "passes",
                "maxdof",
                "hfss",
                "ref",
                "order",
                "lambda",
                "interp",
                "refine",
                "fill",
                "openems",
                "fields",
                "fields_hfss",
                "farfield",
                "ff_step",
                "ff_ref",
                "ff_kind",
                "ff_f",
                "ff_html",
                "ff_svg",
                "band",
                "pml",
                "shrink",
                "wideband",
                "array",
                "dx",
                "dy",
                "steer",
                "taper",
            ];
            let mut a = match kv.get("band") {
                Some(b) => {
                    let p: Vec<f64> = b.split(':').filter_map(|x| x.parse().ok()).collect();
                    if p.len() != 2 {
                        return Err("band=LO:HI (GHz)".into());
                    }
                    trace_core::antenna::StackedPatch::for_band(p[0], p[1])
                }
                None => trace_core::antenna::StackedPatch::default(),
            };
            for (k, v) in &kv {
                if GENERIC.contains(k) {
                    continue;
                }
                let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
                if !a.set(k, x) {
                    return Err(format!(
                        "stacked_patch: unknown key {k} (keys: {})",
                        trace_core::antenna::StackedPatch::KEYS.join(", ")
                    ));
                }
            }
            println!("stacked patch: {}", a.describe());
            a.model()?
        }
        k if k.starts_with("antenna:") => {
            // A parametric antenna: starting dimensions for f (GHz) from the
            // formulas (patch_inset on er, tand, h: FR4 1.6 mm unless
            // set), then any dimension in mm by name.
            let ak = &k["antenna:".len()..];
            let f0 = kv
                .get("f")
                .ok_or("trace fem antenna: give f=GHZ, the design frequency")?
                .parse::<f64>()
                .map_err(|_| "f: not a number")?;
            let mut a = trace_core::antenna::Antenna::new(
                ak,
                f0,
                num("er", 4.4)?,
                num("tand", 0.02)?,
                num("h", 1.6)?,
            )
            .ok_or_else(|| {
                format!(
                    "unknown antenna {ak} (kinds: {})",
                    trace_core::antenna::Antenna::KINDS.join(", ")
                )
            })?;
            const GENERIC: &[&str] = &[
                "f",
                "sweep",
                "zref",
                "ds",
                "passes",
                "maxdof",
                "hfss",
                "ref",
                "order",
                "lambda",
                "interp",
                "refine",
                "fill",
                "openems",
                "fields",
                "fields_hfss",
                "farfield",
                "ff_step",
                "ff_ref",
                "ff_kind",
                "ff_f",
                "ff_html",
                "ff_svg",
                "pml",
                "shrink",
                "wideband",
                "tune",
                "array",
                "dx",
                "dy",
                "steer",
                "taper",
                "vary",
                "band",
                "goal",
                "coupled",
                "board",
            ];
            for (k, v) in &kv {
                if GENERIC.contains(k) {
                    continue;
                }
                let x: f64 = v.parse().map_err(|_| format!("{k}: not a number"))?;
                if !a.set(k, x) {
                    return Err(format!(
                        "{ak}: unknown key {k} (keys: {})",
                        a.keys().join(", ")
                    ));
                }
            }
            println!("{ak}: {}", a.describe());
            // board=FILE: the antenna as a board instead of a solve.
            if let Some(out) = kv.get("board") {
                let trace_core::antenna::Antenna::ProxArray(a) = &a else {
                    return Err(format!("{ak}: board= is for patch_proximity_2x2"));
                };
                let b = a.board()?;
                let p = Path::new(out);
                if out.to_ascii_lowercase().ends_with(".pcbdoc") {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    let d = trace_export::to_altium(&b, &name).map_err(|e| e.to_string())?;
                    std::fs::write(p, d).map_err(|e| format!("{out}: {e}"))?;
                } else {
                    trace_core::file::save(&b, p)?;
                }
                println!("wrote {out}");
                return Ok(());
            }
            // tune=N: up to N solves moving the resonant size until the
            // S11 dip sits on f.
            let tune = num("tune", 0.0)? as usize;
            if tune > 0 {
                let base = fem3d::Setup {
                    max_unknowns: num("maxdof", 650_000.0)? as usize,
                    delta_s: num("ds", 0.02)?,
                    ..fem3d::Setup::default()
                };
                for (i, (d, fd, db)) in a.tune(f0, &base, tune, |_| true)?.iter().enumerate() {
                    println!("tune {}: {d}: dip {fd:.3} GHz {db:.1} dB", i + 1);
                }
                println!("{ak} tuned: {}", a.describe());
            }
            ant_vary = Some(a);
            // PML walls unless pml= or shrink= sets the walls here.
            a.model_with(ant_pml)?
        }
        _ => return Err(format!("unknown model {kind}")),
    };
    // shrink=MM moves every radiation wall in; pml=MM then puts a PML that
    // thick outside each one (the box grows by it), backed by conductor.
    let shrink = num("shrink", 0.0)? * 1e-3;
    let pml = num("pml", 0.0)? * 1e-3;
    // wideband=GHZ: the dielectrics' er and tand are datasheet values at
    // that frequency, moved to each solve frequency (Djordjevic-Sarkar).
    let wideband = num("wideband", 0.0)?;
    let walls = |model: &mut fem3d::Model| {
        model.absorb(shrink, pml);
        if wideband > 0.0 {
            model.spec_ghz = Some(wideband);
        }
    };
    walls(&mut model);
    let crossover = kind == "crossover";
    // A benchmark's own frequency and sweep unless f= or sweep= is given
    // (patch_fr4 at 10 GHz made a 489k-unknown start mesh).
    let case_setup = trace_core::bench::cases()
        .into_iter()
        .find(|c| c.name == kind)
        .map(|c| c.setup);
    let f_default = match kind {
        "crossover" => 6.0,
        "patch_fr4" | "dipole" => 2.45,
        _ => case_setup.as_ref().map_or(10.0, |s| s.f_adapt),
    };
    let f = num("f", f_default)?;
    // coupled=1 with array=: the whole array in one model, a port per
    // element, so the S-matrix holds the coupling between elements.
    let coupled = num("coupled", 0.0)? > 0.0;
    let coupled_spec = if coupled {
        let spec = array_spec(&kv, f)?.ok_or("coupled=1 needs array=NXxNY")?;
        let at: Vec<(f64, f64)> = spec.weights(0.0).iter().map(|&(x, y, _)| (x, y)).collect();
        model = model.tiled(&at)?;
        println!(
            "coupled array: {} x {} elements, {:.2} x {:.2} mm apart, one port each",
            spec.nx,
            spec.ny,
            spec.dx * 1e3,
            spec.dy * 1e3
        );
        Some(spec)
    } else {
        None
    };
    let sweep_spec = kv
        .get("sweep")
        .copied()
        .or(if crossover { Some("0.1:6:60") } else { None });
    let sweep = match sweep_spec {
        Some(s) => {
            let p: Vec<f64> = s
                .split(':')
                .map(|x| x.parse::<f64>().map_err(|_| "sweep: lo:hi:n"))
                .collect::<Result<_, _>>()?;
            if p.len() != 3 || p[2] < 1.0 {
                return Err("sweep: lo:hi:n".into());
            }
            let n = p[2] as usize;
            (0..n)
                .map(|i| {
                    if n == 1 {
                        p[0]
                    } else {
                        p[0] + (p[1] - p[0]) * i as f64 / (n - 1) as f64
                    }
                })
                .collect()
        }
        None if !kv.contains_key("f") => case_setup.map(|s| s.sweep).unwrap_or_default(),
        None => Vec::new(),
    };
    // A waveguide's TE10 port is hundreds of ohms: renormalising it to 50
    // ohm would report a mismatch that is not there (S11 near 0 dB at
    // some lengths), so it keeps its own wave impedance unless asked.
    // An antenna's is against its own port.
    let own = ant_vary.as_ref().map_or(50.0, |a| a.z_port());
    // (Half a connector's middle ports have twice the others' ohms.)
    let half_pins = pins.as_ref().is_some_and(|c| c.half > 0.5);
    let own_z = kind == "waveguide" || half_pins;
    let zref = num("zref", if own_z { 0.0 } else { own })?;
    let hfss_fields = match kv.get("fields_hfss") {
        Some(p) => Some(trace_export::fields::open(Path::new(p), num("ff_f", f)?)?),
        None => None,
    };
    let setup = fem3d::Setup {
        f_adapt: f,
        sweep,
        delta_s: num("ds", 0.02)?,
        max_passes: num("passes", 10.0)? as usize,
        max_unknowns: num("maxdof", 650_000.0)? as usize,
        // HFSS's mesh controls: lambda=N the starting mesh's cells per
        // wavelength in the densest dielectric, refine=Q the share of
        // tetrahedra refined each pass.
        per_lambda: num("lambda", fem3d::Setup::default().per_lambda)?,
        refine: num("refine", fem3d::Setup::default().refine)?,
        fill: num("fill", 0.0)? > 0.0,
        // interp=0: solve every sweep point; else the sweep stops solving
        // once its interpolant is within this of new points.
        interp_tol: num("interp", fem3d::Setup::default().interp_tol)?,
        // order=1: first-order elements, a finer mesh for the same
        // unknowns (thin gaps, many vias).
        order: match num("order", 2.0)? as usize {
            1 => 1,
            2 => 2,
            _ => return Err("order: 1 or 2".into()),
        },
        z_ref: if zref > 0.0 { Some(zref) } else { None },
        // farfield=OUT.csv: the far field (from the fields at ff_f, the
        // adaptive frequency by default) on a fine field grid.
        // fields=OUT.tracefield: E and H on cut planes, for every phase
        // (fields_hfss=ZIP|FOLDER: on the planes HFSS exported, beside its).
        fields: match kv.get("farfield").or(kv.get("fields")) {
            Some(_) => {
                let ff_f = num("ff_f", f)?;
                // A coupled array: all ports driven for the steering and
                // taper (ff_embedded=1: element 1 alone, the others
                // matched, its embedded pattern).
                let weights = match &coupled_spec {
                    Some(spec) if num("ff_embedded", 0.0)? == 0.0 => {
                        let k0 = 2.0 * std::f64::consts::PI * ff_f * 1e9 / 299_792_458.0;
                        spec.weights(k0).iter().map(|e| e.2).collect()
                    }
                    _ => Vec::new(),
                };
                Some(fem3d::FieldAsk {
                    f_ghz: ff_f,
                    port: 0,
                    points: 2_000_000,
                    weights,
                    each: None,
                    planes: match (&hfss_fields, kv.contains_key("fields")) {
                        (Some(h), _) => trace_core::fieldmap::same_planes(h),
                        (None, true) => trace_core::fieldmap::planes_for(&model),
                        _ => Vec::new(),
                    },
                })
            }
            None => render_ask(f),
        },
        start: (pins.as_ref().map(|c| c.mesh(&model, f)))
            .or(wafers.as_ref().map(|c| c.mesh()))
            .or(vias.as_ref().map(|_| trace_core::viafield::mesh(&model, f))),
        ..fem3d::Setup::default()
    };
    // hfss=OUT.py: the HFSS script of this model and setup, not solved here.
    if let Some(path) = kv.get("hfss") {
        let title = format!("Trace {kind} model");
        // (Its results are named after it: three scripts in one folder would
        // write over each other's.)
        let name = (std::path::Path::new(path).file_stem()).and_then(|s| s.to_str());
        let opt = trace_core::hfss::Options {
            name: name.unwrap_or("trace_hfss").to_string(),
            ..Default::default()
        };
        let mut e = trace_core::hfss::script_with(&model, &setup, &title, &opt);
        if let Some(c) = pins.as_ref().filter(|c| c.whole > 0.5) {
            // ports=N: on the N nearest contacts; the rest end in 50 ohm.
            let near = kv.get("ports").and_then(|v| v.parse().ok()).unwrap_or(4);
            let stem = std::path::Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str());
            let ghz = setup.sweep.last().copied().unwrap_or(f);
            e.script = c.script(ghz, near, stem.unwrap_or("connector"))?;
        }
        // vary=KEY:LO:HI,...: those dimensions as HFSS design variables,
        // with an Optimetrics optimisation of S11 over band=LO:HI GHz
        // (f±5% by default) to goal=DB (-15).
        if let Some(spec) = kv.get("vary") {
            let a =
                ant_vary.ok_or("vary= needs a parametric antenna (trace fem antenna KIND ...)")?;
            const D: f64 = 0.5;
            let (mut vars, mut plus, mut minus) = (Vec::new(), Vec::new(), Vec::new());
            for item in spec.split(',') {
                let p: Vec<&str> = item.split(':').collect();
                let (lo, hi) = match (
                    p.get(1).and_then(|x| x.parse::<f64>().ok()),
                    p.get(2).and_then(|x| x.parse::<f64>().ok()),
                ) {
                    (Some(lo), Some(hi)) if p.len() >= 3 && lo < hi => (lo, hi),
                    _ => return Err(format!("vary: {item}: KEY:LO:HI (mm)")),
                };
                let value = a.get(p[0]).ok_or(format!("vary: no dimension {}", p[0]))?;
                let at = |dv: f64| -> Result<String, String> {
                    let mut b = a;
                    b.set(p[0], value + dv);
                    let mut m = b.model_with(ant_pml)?;
                    walls(&mut m);
                    Ok(trace_core::hfss::script(&m, &setup, &title).script)
                };
                plus.push(at(D)?);
                minus.push(at(-D)?);
                vars.push(trace_core::hfss::Var {
                    name: p[0].to_string(),
                    value,
                    lo,
                    hi,
                });
            }
            let (glo, ghi) = match kv.get("band") {
                Some(b) => {
                    let p: Vec<f64> = b.split(':').filter_map(|x| x.parse().ok()).collect();
                    if p.len() != 2 {
                        return Err("band=LO:HI (GHz)".into());
                    }
                    (p[0], p[1])
                }
                None => (f * 0.95, f * 1.05),
            };
            let goal = trace_core::hfss::Goal {
                lo_ghz: glo,
                hi_ghz: ghi,
                db: num("goal", -15.0)?,
            };
            let p = trace_core::hfss::parametric(&e.script, &vars, &plus, &minus, D, &goal)?;
            e.script = p.script;
            e.notes.extend(p.notes);
        }
        std::fs::write(path, &e.script).map_err(|e| format!("{path}: {e}"))?;
        println!("wrote {path} (HFSS IronPython: Tools > Run Script in ANSYS Electronics Desktop)");
        for n in &e.notes {
            println!("Note: {n}");
        }
        return Ok(());
    }
    // openems=OUT.py: the openEMS (FDTD) script of this model, run with
    // Python; it writes OUT_openems.sNp next to itself.
    if let Some(path) = kv.get("openems") {
        let stem = std::path::Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("model")
            .to_string();
        let e =
            trace_core::openems3d::script(&model, &setup, &format!("Trace {kind} model"), &stem)?;
        std::fs::write(path, &e.script).map_err(|e| format!("{path}: {e}"))?;
        println!("wrote {path} (openEMS: python {path}; writes {stem}_openems.s*p beside it)");
        for n in &e.notes {
            println!("Note: {n}");
        }
        return Ok(());
    }
    if render_model(&model, None, &format!("{kind} (3D FEM model)"))? {
        return Ok(());
    }
    let r = fem3d::solve(&model, &setup, |l| {
        eprintln!("{l}");
        true
    })?;
    if r.fields.is_some() {
        render_model(&model, r.fields.as_ref(), &format!("{kind} (3D FEM)"))?;
    }
    println!(
        "{} after {} passes: {} tetrahedra, {} unknowns",
        if r.converged {
            "converged"
        } else {
            "NOT converged"
        },
        r.passes.len(),
        r.tets,
        r.unknowns
    );
    for (i, p) in r.ports.iter().enumerate() {
        let inf = r.info[0][i];
        if i >= model.ports.len() {
            // Lumped ports come after the wave ports and have no mode.
            println!("port {p}: lumped, {:.2} ohm", inf.z0);
            continue;
        }
        println!(
            "port {p}: Z0 {:.2} ohm, Er,eff {:.3}, beta {:.2} rad/m",
            inf.z0, inf.eeff, inf.beta
        );
    }
    let n = r.n();
    for (k, f) in r.f.iter().enumerate() {
        let row: Vec<String> = (0..n * n)
            .map(|i| {
                let s = r.s[k][i];
                format!(
                    "S{}{} {:.2} dB {:.1} deg",
                    i / n + 1,
                    i % n + 1,
                    20.0 * s.norm().max(1e-12).log10(),
                    s.arg().to_degrees()
                )
            })
            .collect();
        println!("{f} GHz  {}", row.join("  "));
    }
    if r.f.len() > 2 {
        for i in 0..n {
            if let Some((fd, db)) = r.dip(i) {
                println!(
                    "dip S{0}{0}: {fd:.4} GHz {db:.2} dB (between the samples)",
                    i + 1
                );
                let more = r.dip_words(i);
                if !more.is_empty() {
                    println!("  {more}");
                }
            }
        }
    }
    if let Some(spec) = &coupled_spec {
        // Each element's active reflection when all are driven for the
        // steering and taper: Γm = Σn Smn an / am.
        let k = (0..r.f.len())
            .min_by(|&a, &b| (r.f[a] - f).abs().total_cmp(&(r.f[b] - f).abs()))
            .ok_or("no S-parameters")?;
        let k0 = 2.0 * std::f64::consts::PI * r.f[k] * 1e9 / 299_792_458.0;
        let w: Vec<_> = spec.weights(k0).iter().map(|e| e.2).collect();
        let act = trace_core::farfield::active_reflection(&r.s[k], &w);
        println!(
            "active reflection at {} GHz, steered to theta {} phi {}:",
            r.f[k], spec.steer.0, spec.steer.1
        );
        for (m, g) in act.iter().enumerate() {
            println!(
                "  P{}: {:.2} dB {:.1} deg",
                m + 1,
                20.0 * g.norm().max(1e-12).log10(),
                g.arg().to_degrees()
            );
        }
        let worst = (0..n)
            .flat_map(|i| (0..n).filter(move |&j| j != i).map(move |j| (i, j)))
            .max_by(|a, b| {
                r.s[k][a.0 * n + a.1]
                    .norm()
                    .total_cmp(&r.s[k][b.0 * n + b.1].norm())
            });
        // Scan blindness: the reflections as the beam moves off broadside.
        println!(
            "scan in the phi {} plane (theta, worst element, rms, whole array):",
            spec.steer.1
        );
        let thetas: Vec<f64> = (0..=6).map(|i| 10.0 * i as f64).collect();
        for (t, worst, rms, all) in
            trace_core::farfield::scan_reflection(&r.s[k], spec, r.f[k], &thetas)
        {
            println!("  {t:>4.0}  {worst:7.2} dB  {rms:7.2} dB  {all:7.2} dB");
        }
        if let Some((i, j)) = worst {
            println!(
                "strongest coupling: S{}{} {:.2} dB",
                i + 1,
                j + 1,
                20.0 * r.s[k][i * n + j].norm().max(1e-12).log10()
            );
        }
    }
    if let Some(c) = &wafers {
        wafers_told(c, board.as_ref(), r.clone(), &kv, out.take())?;
    }
    if let Some(b) = &vias {
        breakout_told(b, &r)?;
    }
    if let Some(c) = &pins {
        seen_told(&c.seen(&r)?, kv.get("csv").copied())?;
    }
    if crossover {
        crossover_report(&r, kv.get("ref").copied())?;
    }
    if let Some(o) = out {
        std::fs::write(o, r.touchstone()).map_err(|e| format!("{o}: {e}"))?;
        println!("wrote {o}");
    }
    if let (Some(path), Some(m)) = (kv.get("fields"), &r.map) {
        let mut m = m.clone();
        if let Some(h) = hfss_fields {
            let turn = m.set_reference(h)?;
            println!("HFSS's phase starts {turn:.1} degrees ahead (another place in the feed); taken out");
        }
        fields_report(&m);
        std::fs::write(path, m.to_bytes()?).map_err(|e| format!("{path}: {e}"))?;
        println!("wrote {path} (Trace: Antenna > Fields > Open; or trace fields {path} out.gif)");
    }
    if let Some(path) = kv.get("farfield") {
        let kind_name = kind;
        let g = r
            .fields
            .as_ref()
            .ok_or("no fields were kept for the far field")?;
        // |S11| at the field's frequency: the sweep point nearest it.
        let k = (0..r.f.len())
            .min_by(|&a, &b| {
                (r.f[a] - g.f_ghz)
                    .abs()
                    .total_cmp(&(r.f[b] - g.f_ghz).abs())
            })
            .ok_or("no S-parameters")?;
        let s11 = if g.port == "array" {
            let k0 = 2.0 * std::f64::consts::PI * g.f_ghz * 1e9 / 299_792_458.0;
            let spec = coupled_spec
                .as_ref()
                .ok_or("array fields without an array")?;
            let w: Vec<_> = spec.weights(k0).iter().map(|e| e.2).collect();
            println!("far field of the coupled array, every element driven (mutual coupling in)");
            trace_core::farfield::array_mismatch(&r.s[k], &w)
        } else {
            r.s[k][0].norm()
        };
        let step = num("ff_step", 2.0)?;
        let mut ff = trace_core::farfield::compute(&model, g, Some(s11), step)?;
        // array=NXxNY [dx dy mm, λ/2 by default] [steer=θ:φ] [taper=
        // uniform|cos|cos2]: the pattern of a planar array of this element
        // (pattern multiplication, no mutual coupling).
        if let (Some(spec), false) = (array_spec(&kv, ff.f_ghz)?, coupled) {
            let (nx, ny, steer) = (spec.nx, spec.ny, spec.steer);
            println!(
                "array {nx} x {ny}, spacing {:.2} x {:.2} mm, steered to theta {} phi {}, {:?} taper",
                spec.dx * 1e3,
                spec.dy * 1e3,
                steer.0,
                steer.1,
                spec.taper
            );
            if spec.grating_lobe(ff.f_ghz) {
                println!("Note: the spacing lets a grating lobe into real space at this steering");
            }
            ff = ff.array(&spec);
        }
        let kind = match kv.get("ff_kind").copied().unwrap_or("gain") {
            "gain" => 0,
            "realized" | "realised" => 1,
            "dir" | "directivity" => 2,
            "rhcp" => 3,
            "lhcp" => 4,
            o => {
                return Err(format!(
                    "ff_kind: gain, realized, dir, rhcp or lhcp, not {o}"
                ))
            }
        };
        print_farfield(&ff);
        std::fs::write(path, ff.csv(kind)).map_err(|e| format!("{path}: {e}"))?;
        println!("wrote {path}");
        // ff_html=OUT.html: the 3D pattern round the model, polar cuts.
        if let Some(h) = kv.get("ff_html") {
            std::fs::write(h, ff.html(&format!("{kind_name} far field"), Some(&model)))
                .map_err(|e| format!("{h}: {e}"))?;
            println!("wrote {h} (interactive far field)");
        }
        // ff_svg=OUT.svg: the phi 0 and 90 planes as polar plots.
        if let Some(p) = kv.get("ff_svg") {
            std::fs::write(p, ff.cuts_svg(&format!("{kind_name} far field")))
                .map_err(|e| format!("{p}: {e}"))?;
            println!("wrote {p} (polar cuts)");
        }
        if let Some(rp) = kv.get("ff_ref") {
            let text = std::fs::read_to_string(rp).map_err(|e| format!("{rp}: {e}"))?;
            for l in trace_core::farfield::compare_csv(&ff, &text, kind)? {
                println!("against {rp}: {l}");
            }
        }
    }
    Ok(())
}

/// The planes of a field map, and how each agrees with HFSS's.
fn fields_report(m: &trace_core::emfield::FieldMap) {
    use trace_core::emfield::{si, Quantity};
    println!(
        "fields at {} GHz, 1 W in, {} planes:",
        m.f_ghz,
        m.planes.len()
    );
    let agree = m.agreement();
    for (i, p) in m.planes.iter().enumerate() {
        println!(
            "  {i}: {} ({} x {} points), |E| up to {} V/m, |H| up to {} A/m",
            p.name,
            p.u.len(),
            p.v.len(),
            si(m.plane_top(i, Quantity::E)),
            si(m.plane_top(i, Quantity::H))
        );
        if let Some(a) = agree.get(i) {
            println!(
                "     like HFSS: E {:.1}%, H {:.1}%; level E {:+.2} dB, H {:+.2} dB; phase E {:+.1}, H {:+.1} deg ({} points)",
                a.like[0] * 100.0,
                a.like[1] * 100.0,
                a.level_db[0],
                a.level_db[1],
                a.ahead[0],
                a.ahead[1],
                a.points
            );
        }
    }
}

/// `trace fields MAP [OUT.gif|OUT.png|OUT.tracefield] [--plane N]
/// [--quantity E|H|energy|current] [--range DB] [--hfss ZIP|FOLDER]
/// [--phases 0,45,90,135]`.
fn fields_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::emfield::{png, Quantity};
    let (mut plane, mut q, mut range) = (0usize, Quantity::E, 30.0f64);
    let mut phases = vec![0.0, 45.0, 90.0, 135.0];
    let (mut out, mut hfss) = (None, None);
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let mut val = || it.next().copied().ok_or(format!("{a}: a value"));
        match a {
            "--plane" => plane = val()?.parse()?,
            "--quantity" => {
                q = Quantity::parse(val()?).ok_or("--quantity E|H|energy|current")?;
            }
            "--range" => range = val()?.parse()?,
            "--hfss" => hfss = Some(val()?),
            "--phases" => {
                phases = val()?
                    .split(',')
                    .map(str::parse)
                    .collect::<Result<_, _>>()?;
            }
            _ if a.starts_with("--") => return Err(format!("unknown option {a}").into()),
            _ => out = Some(a),
        }
    }
    let mut m = trace_export::fields::open(Path::new(file), 0.0)?;
    if let Some(h) = hfss {
        let r = trace_export::fields::open(Path::new(h), m.f_ghz)?;
        let turn = m.set_reference(r)?;
        println!("HFSS's phase starts {turn:.1} degrees ahead; taken out");
    }
    fields_report(&m);
    if plane >= m.planes.len() {
        return Err(format!("--plane 0 to {}", m.planes.len() - 1).into());
    }
    if let Some(out) = out {
        let low = out.to_ascii_lowercase();
        let bytes = if low.ends_with(".gif") {
            m.pair_gif(plane, q, range, 24)
        } else if low.ends_with(".png") {
            png(&m.sheet(plane, q, range, &phases))
        } else if low.ends_with(".tracefield") {
            m.to_bytes()?
        } else {
            return Err("write .gif, .png or .tracefield".into());
        };
        std::fs::write(out, bytes)?;
        println!("wrote {out}");
    }
    Ok(())
}

/// The antenna's figures from its far field.
/// array=NXxNY [dx= dy= mm, λ/2 at f_ghz by default] [steer=θ:φ]
/// [taper=uniform|cos|cos2].
fn array_spec(
    kv: &std::collections::HashMap<&str, &str>,
    f_ghz: f64,
) -> Result<Option<trace_core::farfield::ArraySpec>, String> {
    use trace_core::farfield::{ArraySpec, Taper};
    let Some(a) = kv.get("array") else {
        return Ok(None);
    };
    let (nx, ny) = a
        .split_once(['x', 'X'])
        .and_then(|(x, y)| Some((x.parse::<usize>().ok()?, y.parse::<usize>().ok()?)))
        .filter(|&(x, y)| x >= 1 && y >= 1)
        .ok_or("array=NXxNY, e.g. array=4x4")?;
    let half = 299_792_458.0 / (f_ghz * 1e9) / 2.0 * 1e3;
    let mm = |k: &str| -> Result<f64, String> {
        kv.get(k).map_or(Ok(half), |v| {
            v.parse::<f64>().map_err(|_| format!("{k}: not a number"))
        })
    };
    let steer = match kv.get("steer") {
        Some(v) => {
            let p: Vec<f64> = v.split(':').filter_map(|x| x.parse().ok()).collect();
            if p.len() != 2 {
                return Err("steer=THETA:PHI (degrees)".into());
            }
            (p[0], p[1])
        }
        None => (0.0, 0.0),
    };
    Ok(Some(ArraySpec {
        nx,
        ny,
        dx: mm("dx")? * 1e-3,
        dy: mm("dy")? * 1e-3,
        steer,
        taper: match kv.get("taper").copied().unwrap_or("uniform") {
            "uniform" => Taper::Uniform,
            "cos" | "cosine" => Taper::Cosine,
            "cos2" => Taper::Cosine2,
            o => return Err(format!("taper: uniform, cos or cos2, not {o}")),
        },
    }))
}

fn print_farfield(ff: &trace_core::farfield::FarField) {
    use trace_core::farfield::db;
    let k = ff.peak();
    let n = ff.phi.len();
    let (th, ph) = (ff.theta[k / n], ff.phi[k % n]);
    println!(
        "far field at {:.4} GHz ({} surface points): radiated {:.4e} W (pattern) / {:.4e} W (flux), dielectric loss {:.4e} W",
        ff.f_ghz, ff.points, ff.p_rad, ff.p_flux, ff.p_diel
    );
    println!(
        "  peak at theta {th} phi {ph}: directivity {:.2} dBi, gain {:.2} dBi, realised gain {:.2} dBi; radiation efficiency {:.1}%",
        db(ff.directivity(k)),
        db(ff.gain(k)),
        db(ff.realised_gain(k)),
        100.0 * ff.efficiency()
    );
    println!(
        "  polarisation at the peak: theta {:.0}%, phi {:.0}%, RHCP {:.0}%, LHCP {:.0}%; axial ratio {:.1} dB",
        100.0 * ff.pol_share(k, 0),
        100.0 * ff.pol_share(k, 1),
        100.0 * ff.pol_share(k, 2),
        100.0 * ff.pol_share(k, 3),
        ff.axial_ratio_db(k).min(99.0)
    );
    // Half-power beamwidths in the phi = 0 and phi = 90 planes through
    // the peak's side.
    for cut in [0.0, 90.0] {
        let Some(j) = ff.phi.iter().position(|&p| (p - cut).abs() < 1e-6) else {
            continue;
        };
        let jb = ff
            .phi
            .iter()
            .position(|&p| (p - (cut + 180.0)).abs() < 1e-6);
        // The cut as theta from -180 to 180 (negative: the opposite phi).
        let mut line: Vec<(f64, f64)> = Vec::new();
        if let Some(jb) = jb {
            for (i, t) in ff.theta.iter().enumerate().rev() {
                line.push((-t, ff.u[i * n + jb]));
            }
        }
        for (i, t) in ff.theta.iter().enumerate() {
            line.push((*t, ff.u[i * n + j]));
        }
        let (im, um) = line
            .iter()
            .enumerate()
            .max_by(|a, b| a.1 .1.total_cmp(&b.1 .1))
            .map(|(i, p)| (i, p.1))
            .unwrap_or((0, 0.0));
        let half = um / 2.0;
        let lo = (0..im).rev().find(|&i| line[i].1 < half).map(|i| line[i].0);
        let hi = (im..line.len())
            .find(|&i| line[i].1 < half)
            .map(|i| line[i].0);
        match (lo, hi) {
            (Some(a), Some(b)) => println!(
                "  phi {cut} plane: peak at theta {}, half-power beamwidth {:.0} deg",
                line[im].0,
                b - a
            ),
            _ => println!(
                "  phi {cut} plane: peak at theta {}, no half-power edges",
                line[im].0
            ),
        }
    }
}

/// The 3D FEM benchmarks: each case's HFSS script (solving and exporting
/// by itself) and, unless --no-solve, Trace's own solution, in `dir`.
fn bench(dir: &str, rest: &[&str]) -> Result<(), String> {
    use trace_core::{bench, fem3d, hfss};
    let mut solve = true;
    let mut maxdof = 300_000usize;
    let mut order = 2usize;
    let mut only: Vec<&str> = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match *a {
            "--no-solve" => solve = false,
            "--maxdof" => maxdof = it.next().and_then(|x| x.parse().ok()).ok_or("--maxdof N")?,
            "--order" => {
                order = it
                    .next()
                    .and_then(|x| x.parse().ok())
                    .filter(|o| *o == 1 || *o == 2)
                    .ok_or("--order 1|2")?
            }
            o if !o.starts_with("--") => only.push(o),
            o => return Err(format!("unknown option {o}")),
        }
    }
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let cases: Vec<bench::Case> = bench::cases()
        .into_iter()
        .filter(|c| only.is_empty() || only.contains(&c.name))
        .collect();
    if cases.is_empty() {
        return Err("no such case (msline, stub, iris, via, crossover)".into());
    }
    let mut readme = String::from(
        "Trace 3D FEM benchmarks\n\n\
         In ANSYS Electronics Desktop (HFSS): Tools > Run Script..., pick a\n\
         <case>_hfss.py. It builds the model, solves it, and writes\n\
         <case>_hfss.sNp next to the script (or in your home folder if HFSS\n\
         does not say where the script is; the message window shows the path).\n\
         Bring the .sNp files back into this folder, then for each case:\n\n\
         \ttrace sparam compare <case>_trace.s2p <case>_hfss.s2p\n\n\
         (the crossover's HFSS file has 4 ports, the DC line's too:\n\
         compare uses ports 1 and 2 of each)\n\n\
         Cases:\n",
    );
    for c in cases {
        let script = hfss::script_with(
            &c.model,
            &c.setup,
            &format!("Trace benchmark {}: {}", c.name, c.about),
            &hfss::Options {
                run: true,
                name: format!("{}_hfss", c.name),
                ..Default::default()
            },
        );
        let py = dir.join(format!("{}_hfss.py", c.name));
        std::fs::write(&py, &script.script).map_err(|e| format!("{}: {e}", py.display()))?;
        println!("{}: {} -> {}", c.name, c.about, py.display());
        for n in &script.notes {
            println!("  note: {n}");
        }
        readme.push_str(&format!("  {:<10} {}\n", c.name, c.about));
        if !solve {
            continue;
        }
        let setup = fem3d::Setup {
            max_unknowns: maxdof,
            order,
            ..c.setup
        };
        let t0 = std::time::Instant::now();
        let r = fem3d::solve(&c.model, &setup, |l| {
            eprintln!("  {l}");
            true
        })?;
        let out = dir.join(format!("{}_trace.s{}p", c.name, r.n()));
        std::fs::write(&out, r.touchstone()).map_err(|e| format!("{}: {e}", out.display()))?;
        println!(
            "  Trace: {} after {} passes, {} unknowns, {:.0} s -> {}",
            if r.converged {
                "converged"
            } else {
                "NOT converged"
            },
            r.passes.len(),
            r.unknowns,
            t0.elapsed().as_secs_f64(),
            out.display()
        );
    }
    let rm = dir.join("README.txt");
    std::fs::write(&rm, readme).map_err(|e| format!("{}: {e}", rm.display()))?;
    println!("wrote {}", rm.display());
    Ok(())
}

/// Two S-parameter files side by side (ports 1 and 2 of each): return and
/// insertion loss, S21's phase, a notch's frequency, the largest gaps, and
/// a verdict.
fn compare_sparams(a: &str, b: &str, rest: &[&str]) -> Result<(), String> {
    use trace_core::touchstone;
    let all = rest.contains(&"--all");
    let is_csv = |p: &str| p.to_ascii_lowercase().ends_with(".csv");
    let one_port = |p: &str| -> Result<bool, String> {
        Ok(is_csv(p) || touchstone::read(std::path::Path::new(p))?.ports == 1)
    };
    if one_port(a)? || one_port(b)? {
        return compare_return_loss(a, b, all);
    }
    let na = touchstone::read(std::path::Path::new(a))?;
    let nb = touchstone::read(std::path::Path::new(b))?;
    if na.ports < 2 || nb.ports < 2 {
        return Err("both files need at least 2 ports".into());
    }
    let db = |x: f64| -20.0 * x.max(1e-12).log10();
    let ph = |c: trace_core::fdtd::Cx| c.im.atan2(c.re).to_degrees();
    let (fb0, fb1) = (
        nb.f.first().copied().unwrap_or(0.0),
        nb.f.last().copied().unwrap_or(0.0),
    );
    // (f, RL a, RL b, IL a, IL b, phase a, phase b)
    type Row = (f64, f64, f64, f64, f64, f64, f64);
    let mut rows: Vec<Row> = Vec::new();
    for (k, &f) in na.f.iter().enumerate() {
        if f < fb0 - 1e-9 || f > fb1 + 1e-9 {
            continue;
        }
        let Some(sb) = nb.at(f) else { continue };
        let sa = &na.s[k];
        let (pa, pb) = (na.ports, nb.ports);
        rows.push((
            f,
            db(sa[0].abs()),
            db(sb[0].abs()),
            db(sa[pa].abs()),
            db(sb[pb].abs()),
            ph(sa[pa]),
            ph(sb[pb]),
        ));
    }
    if rows.is_empty() {
        return Err("the files share no frequencies".into());
    }
    println!("A: {a} ({} ports)\nB: {b} ({} ports)\n", na.ports, nb.ports);
    println!("    GHz    RL A    RL B     IL A     IL B   S21 deg A      B");
    let step = if all {
        1
    } else {
        rows.len().div_ceil(15).max(1)
    };
    for r in rows.iter().step_by(step) {
        println!(
            "{:>7.3} {:>7.2} {:>7.2} {:>8.3} {:>8.3} {:>11.1} {:>6.1}",
            r.0, r.1, r.2, r.3, r.4, r.5, r.6
        );
    }
    let wrap = |d: f64| (d + 540.0).rem_euclid(360.0) - 180.0;
    // Return loss is compared where either side is under 35 dB: deeper
    // than that both are "matched" and the difference is noise.
    let d_rl = rows
        .iter()
        .filter(|r| r.1.min(r.2) < 35.0)
        .map(|r| (r.1 - r.2).abs())
        .fold(0.0f64, f64::max);
    let d_il = rows
        .iter()
        .map(|r| (r.3 - r.4).abs())
        .fold(0.0f64, f64::max);
    let d_ph = rows
        .iter()
        .filter(|r| r.3.max(r.4) < 20.0)
        .map(|r| wrap(r.5 - r.6).abs())
        .fold(0.0f64, f64::max);
    println!();
    println!("largest gap: return loss {d_rl:.2} dB (where under 35 dB), insertion loss {d_il:.3} dB, S21 phase {d_ph:.1} deg");
    let mut pass = d_rl <= 3.0 && d_il <= 0.2 && d_ph <= 5.0;
    // A notch: where S21 falls deepest, if it falls past 10 dB.
    let deepest = |il: &dyn Fn(&Row) -> f64| {
        rows.iter()
            .map(|r| (r.0, il(r)))
            .fold((0.0, 0.0), |m, x| if x.1 > m.1 { x } else { m })
    };
    let (fa, ia) = deepest(&|r| r.3);
    let (fb, ib) = deepest(&|r| r.4);
    if ia > 10.0 || ib > 10.0 {
        let d = (fa - fb).abs() / fb.max(1e-9) * 100.0;
        println!("notch: A {fa:.3} GHz ({ia:.1} dB), B {fb:.3} GHz ({ib:.1} dB), {d:.2}% apart (sampled; --all lists every point)");
        pass &= d <= 1.5;
    }
    println!(
        "{} (limits: return loss 3 dB, insertion loss 0.2 dB, phase 5 deg, notch 1.5%)",
        if pass { "AGREE" } else { "DIFFER" }
    );
    Ok(())
}

/// Return loss (dB, positive) against GHz from a Touchstone file (S11) or a
/// CSV export (HFSS: "Freq [GHz]","dB(S(1,1))"; MHz too).
fn return_loss_curve(p: &str) -> Result<Vec<(f64, f64)>, String> {
    if p.to_ascii_lowercase().ends_with(".csv") {
        let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
        let mut lines = text.lines();
        let head = lines.next().unwrap_or("").to_ascii_lowercase();
        let scale = if head.contains("[mhz]") {
            1e-3
        } else if head.contains("[hz]") {
            1e-9
        } else {
            1.0
        };
        let mut out = Vec::new();
        for l in lines {
            let v: Vec<f64> = l
                .split(',')
                .filter_map(|x| x.trim().trim_matches('"').parse().ok())
                .collect();
            if v.len() >= 2 {
                // dB(S11) is negative; return loss is its size.
                out.push((v[0] * scale, v[1].abs()));
            }
        }
        if out.is_empty() {
            return Err(format!("{p}: no frequency, dB rows"));
        }
        return Ok(out);
    }
    let n = trace_core::touchstone::read(std::path::Path::new(p))?;
    Ok(n.f
        .iter()
        .zip(&n.s)
        .map(|(&f, s)| (f, -20.0 * s[0].abs().max(1e-12).log10()))
        .collect())
}

/// Two return-loss curves side by side: the largest gap, and each one's
/// dips (resonances) matched to the other's nearest.
fn compare_return_loss(a: &str, b: &str, all: bool) -> Result<(), String> {
    let ca = return_loss_curve(a)?;
    let cb = return_loss_curve(b)?;
    let at = |c: &[(f64, f64)], f: f64| -> Option<f64> {
        let k = c.partition_point(|p| p.0 < f);
        if k == 0 {
            return ((c[0].0 - f).abs() < 1e-9).then_some(c[0].1);
        }
        let (p, q) = (c[k - 1], *c.get(k)?);
        Some(p.1 + (q.1 - p.1) * (f - p.0) / (q.0 - p.0).max(1e-12))
    };
    let rows: Vec<(f64, f64, f64)> = ca
        .iter()
        .filter_map(|&(f, r)| at(&cb, f).map(|rb| (f, r, rb)))
        .collect();
    if rows.is_empty() {
        return Err("the curves share no frequencies".into());
    }
    println!("A: {a}\nB: {b}\n\n    GHz    RL A    RL B");
    let step = if all {
        1
    } else {
        rows.len().div_ceil(20).max(1)
    };
    for r in rows.iter().step_by(step) {
        println!("{:>7.3} {:>7.2} {:>7.2}", r.0, r.1, r.2);
    }
    let gap = rows
        .iter()
        .filter(|r| r.1.min(r.2) < 35.0)
        .map(|r| (r.1 - r.2).abs())
        .fold(0.0f64, f64::max);
    // Dips: local return-loss peaks at least 3 dB above the curve's least.
    let dips = |c: &[(f64, f64)]| -> Vec<(f64, f64)> {
        let floor = c.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        (1..c.len().saturating_sub(1))
            .filter(|&i| c[i].1 >= c[i - 1].1 && c[i].1 > c[i + 1].1 && c[i].1 > floor + 3.0)
            .map(|i| c[i])
            .collect()
    };
    let (da, db) = (dips(&ca), dips(&cb));
    let mut worst = 0.0f64;
    println!();
    for &(fb, rb) in &db {
        match da
            .iter()
            .min_by(|x, y| (x.0 - fb).abs().total_cmp(&(y.0 - fb).abs()))
        {
            Some(&(fa, ra)) => {
                let d = (fa - fb).abs() / fb * 100.0;
                worst = worst.max(d);
                println!(
                    "dip: B {fb:.3} GHz ({rb:.1} dB), A {fa:.3} GHz ({ra:.1} dB): {d:.2}% apart"
                );
            }
            None => {
                worst = f64::INFINITY;
                println!("dip: B {fb:.3} GHz ({rb:.1} dB): none in A");
            }
        }
    }
    println!("largest return-loss gap {gap:.2} dB (where under 35 dB)");
    let pass = gap <= 3.0 && worst <= 2.0;
    println!(
        "{} (limits: return loss 3 dB, dips 2%)",
        if pass { "AGREE" } else { "DIFFER" }
    );
    Ok(())
}

/// The crossover's grade against the X2AS-class limits, and with `ref` (a
/// measured .s2p of the RF path) the same for it and the two side by side.
fn crossover_report(
    r: &trace_core::fem3d::Solution,
    reference: Option<&str>,
) -> Result<(), String> {
    use trace_core::crossover::{grade, report};
    let n = r.n();
    let p1 = r
        .ports
        .iter()
        .position(|p| p == "RF1")
        .ok_or("no RF1 port")?;
    let p2 = r
        .ports
        .iter()
        .position(|p| p == "RF2")
        .ok_or("no RF2 port")?;
    let pts: Vec<(f64, f64, f64, f64)> =
        r.f.iter()
            .enumerate()
            .map(|(k, &f)| {
                let s = &r.s[k];
                (
                    f,
                    s[p1 * n + p1].norm(),
                    s[p2 * n + p1].norm(),
                    s[p2 * n + p2].norm(),
                )
            })
            .collect();
    println!();
    println!("Trace model against the X2AS limits:");
    print!("{}", report(&grade(&pts)));
    let Some(path) = reference else {
        return Ok(());
    };
    let net = trace_core::touchstone::read(std::path::Path::new(path))?;
    if net.ports != 2 {
        return Err(format!("{path}: expected a 2-port file"));
    }
    let meas: Vec<(f64, f64, f64, f64)> = net
        .f
        .iter()
        .zip(&net.s)
        .map(|(&f, s)| (f, s[0].abs(), s[2].abs(), s[3].abs()))
        .collect();
    println!("Measured ({path}) against the same limits:");
    print!("{}", report(&grade(&meas)));
    println!();
    println!("   GHz   RL model  RL meas   IL model  IL meas   S21 phase model  meas");
    let db = |x: f64| -20.0 * x.max(1e-12).log10();
    for (k, &f) in r.f.iter().enumerate() {
        let Some(m) = net.at(f) else { continue };
        let s = &r.s[k];
        let (s11, s21) = (s[p1 * n + p1], s[p2 * n + p1]);
        println!(
            "{f:>6.2}  {:>8.1}  {:>8.1}  {:>8.3}  {:>8.3}  {:>15.1}  {:>5.1}",
            db(s11.norm()),
            db(m[0].abs()),
            db(s21.norm()),
            db(m[2].abs()),
            s21.arg().to_degrees(),
            m[2].im.atan2(m[2].re).to_degrees()
        );
    }
    Ok(())
}

fn rules(file: &str) -> Res {
    use trace_core::rules;
    let b = board(file)?;
    for cat in rules::Category::ALL {
        let mut kinds: Vec<&str> = Vec::new();
        for r in &b.rules {
            if rules::category(&r.kind) == cat
                && !kinds.iter().any(|k| k.eq_ignore_ascii_case(&r.kind))
            {
                kinds.push(&r.kind);
            }
        }
        if kinds.is_empty() {
            continue;
        }
        println!("{}", cat.label());
        for kind in kinds {
            let idx = rules::of_kind(&b.rules, kind);
            let label = rules::info(kind).map_or(kind, |k| k.label);
            println!("  {label} ({})", idx.len());
            for i in idx {
                let r = &b.rules[i];
                let state = if r.enabled { "" } else { "  [disabled]" };
                let scope = r
                    .scope
                    .iter()
                    .take(if rules::info(kind).is_some_and(|k| k.binary) {
                        2
                    } else {
                        1
                    })
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("  |  ");
                println!(
                    "    {:>2} {:<30} {:<44} {}{state}",
                    r.priority,
                    clip(&r.name, 30),
                    clip(&scope, 44),
                    rules::summary(r)
                );
            }
        }
    }
    Ok(())
}

/// Scopes that do not read, terms Trace does not judge, and rule problems.
fn rules_check(file: &str) -> Res {
    use trace_core::rules;
    let b = board(file)?;
    let p = rules::problems(&b.rules);
    for (i, what) in &p {
        println!("{} ({}): {what}", b.rules[*i].name, b.rules[*i].kind);
    }
    let mut unknown: Vec<String> = Vec::new();
    for r in &b.rules {
        for s in &r.scope {
            if let Ok(u) = rules::check_scope(s) {
                for w in u {
                    if !unknown.contains(&w) {
                        unknown.push(w);
                    }
                }
            }
        }
    }
    if !unknown.is_empty() {
        println!(
            "Scope terms kept for Altium but not judged by Trace: {}",
            unknown.join(", ")
        );
    }
    println!("{} rules, {} problems", b.rules.len(), p.len());
    Ok(())
}

/// Changes a board's rules and writes it as a PcbDoc (over the original's
/// records when it is one).
fn rules_edit(
    file: &str,
    out: &str,
    f: impl FnOnce(&mut Board) -> Result<String, Box<dyn std::error::Error>>,
) -> Res {
    let mut b = board(file)?;
    let said = f(&mut b)?;
    println!("{said}");
    let name = std::path::Path::new(out)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if file.to_ascii_lowercase().ends_with(".pcbdoc") {
        let (bytes, report) = trace_export::to_altium_over(std::path::Path::new(file), &b, &name)?;
        std::fs::write(out, bytes)?;
        println!("wrote {out} ({})", report.summary());
        for n in &report.notes {
            println!("  note: {n}");
        }
    } else {
        std::fs::write(out, trace_export::to_altium(&b, &name)?)?;
        println!("wrote {out}");
    }
    let back = trace_altium::read_pcbdoc(out)?;
    println!("read back: {} rules", back.rules.len());
    Ok(())
}

/// The rule of each kind that applies to one net.
fn rules_net(file: &str, net: &str) -> Res {
    use trace_core::rules;
    let b = board(file)?;
    let n = b
        .nets
        .iter()
        .position(|x| x.name.eq_ignore_ascii_case(net))
        .ok_or_else(|| format!("no net {net}"))?;
    let r = rules::Resolver::new(&b);
    println!(
        "Rules that apply to {} (highest priority that takes it):",
        b.nets[n].name
    );
    for (kind, name, what) in r.report(n as u32) {
        let label = rules::info(&kind).map_or(kind.as_str(), |k| k.label);
        println!("  {label:<30} {name:<30} {what}");
    }
    let copper: Vec<String> = b.stackup.copper_layers().map(|l| l.name.clone()).collect();
    for (l, name) in copper.iter().enumerate() {
        let w = r.width(n as u32, l as u8).map(|w| format!("{:.3}", w.0[1]));
        let p = r
            .pair(n as u32, l as u8)
            .map(|((w, g), _)| format!("pair {w:.3}/{g:.3}"));
        if w.is_some() || p.is_some() {
            println!(
                "    {name:<16} width {}  {}",
                w.unwrap_or_else(|| "-".into()),
                p.unwrap_or_default()
            );
        }
    }
    Ok(())
}

fn rules_params(file: &str) -> Res {
    let b = board(file)?;
    for r in &b.rules {
        println!(
            "{} | {} | en={} pri={} | {:?}",
            r.kind, r.name, r.enabled, r.priority, r.scope
        );
        for (k, v) in &r.params {
            println!("    {k}={v}");
        }
    }
    Ok(())
}

/// The field solver on every copper layer.
fn field_layers(file: &str) -> Res {
    let Design::Board(b) = load(file)? else {
        return Err("field needs a board".into());
    };
    let geo = b.layer_geometry();
    let t0 = std::time::Instant::now();
    println!(
        "{:<14} {:>15} {:>12} {:>15} {:>7} {:>7} {:>8}",
        "layer", "50R w field/ipc", "Z0 at w ipc", "100R w/s field", "ps/in", "dB/in", "dB/in"
    );
    println!(
        "{:<14} {:>15} {:>12} {:>15} {:>7} {:>7} {:>8}",
        "", "mil", "ohm", "mil", "", "1 GHz", "10 GHz"
    );
    for g in &geo {
        let Some(w) = g.width_for_field(50.0) else {
            println!("{:<14} -", g.name);
            continue;
        };
        let wd = w * 0.75;
        let s = g.gap_for_field(wd, 100.0);
        let l = trace_core::field::single(g, w).ok_or("solver failed")?;
        let td = g.tan_d.unwrap_or(0.02);
        println!(
            "{:<14} {:>7.2}/{:<7} {:>12.1} {:>15} {:>7.0} {:>7.3} {:>8.3}",
            g.name,
            w,
            g.width_for(50.0)
                .map(|x| format!("{x:.2}"))
                .unwrap_or_else(|| "-".into()),
            g.z0(w),
            s.map(|s| format!("{wd:.2}/{s:.2}"))
                .unwrap_or_else(|| "-".into()),
            l.ps_per_in(),
            l.db_per_in(1e9, td, g.rough_um),
            l.db_per_in(1e10, td, g.rough_um)
        );
    }
    println!(
        "\n(Df {} where the stack-up gives none; solved in {:.1} s)",
        0.02,
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

/// One cross-section from the field solver.
fn field_one(file: &str, layer: &str, w: &str, rest: &[&str]) -> Res {
    let Design::Board(b) = load(file)? else {
        return Err("field needs a board".into());
    };
    let geo = b.layer_geometry();
    let g = layer
        .parse::<usize>()
        .ok()
        .and_then(|n| geo.get(n.checked_sub(1)?))
        .or_else(|| geo.iter().find(|g| g.name.eq_ignore_ascii_case(layer)))
        .ok_or_else(|| {
            format!(
                "no copper layer {layer}; layers: {}",
                geo.iter()
                    .map(|g| g.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
    let len = |v: &str| -> Result<f64, String> {
        let (n, k) = match v.strip_suffix("mm") {
            Some(n) => (n, 1.0 / 0.0254),
            None => (v.trim_end_matches("mil"), 1.0),
        };
        n.parse::<f64>()
            .map(|x| x * k)
            .map_err(|_| format!("not a length: {v}"))
    };
    let w = len(w)?;
    // `--ground G`: ground copper G beside the track on its own layer.
    let mut side = None;
    let mut args: Vec<&str> = Vec::new();
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        if a == "--ground" {
            side = Some(len(it.next().ok_or("--ground needs a gap")?)?);
        } else {
            args.push(a);
        }
    }
    let rest = args.as_slice();
    let (s, out) = match rest {
        [] => (None, None),
        [x] if x.ends_with(".svg") => (None, Some(*x)),
        [x] => (Some(len(x)?), None),
        [x, o] => (Some(len(x)?), Some(*o)),
        _ => return Err("too many arguments".into()),
    };
    let fmt = |v: Option<f64>| v.map_or("-".into(), |x| format!("{x:.2}"));
    println!(
        "{}: copper {:.2} mil, {} mil above, {} mil below, Er {:.2}{}",
        g.name,
        g.t,
        fmt(g.above),
        fmt(g.below),
        g.er,
        g.mask
            .map(|m| format!(", solder mask {:.2} mil Er {:.2}", m[0], m[1]))
            .unwrap_or_default()
    );
    for (side, sl) in [("above", &g.slabs_above), ("below", &g.slabs_below)] {
        if !sl.is_empty() {
            let v: Vec<String> = sl
                .iter()
                .map(|x| {
                    format!(
                        "{:.2} mil Er {:.2}{}",
                        x[0],
                        x[1],
                        if x[2] >= 0.0 {
                            format!(" Df {:.4}", x[2])
                        } else {
                            String::new()
                        }
                    )
                })
                .collect();
            println!("  {side}: {}", v.join(", "));
        }
    }
    let t0 = std::time::Instant::now();
    let td = g.tan_d.unwrap_or(0.02);
    let (pic, title) = match s {
        None => {
            let (l, pic) = trace_core::field::single_picture(g, w, side).ok_or("solver failed")?;
            if let Some(gap) = side {
                println!("ground beside the track {gap:.2} mil from each edge (coplanar)");
            }
            println!(
                "track {w:.2} mil: Z0 {:.2} ohm (microstrip/stripline formula {:.2}), Er eff {:.3}, {:.1} ps/in",
                l.z0,
                g.z0(w),
                l.eeff,
                l.ps_per_in()
            );
            println!(
                "  L {:.2} nH/in, C {:.3} pF/in, R dc {:.3} ohm/in, R 1 GHz {:.3} ohm/in (smooth)",
                l.l * 0.0254 * 1e9,
                l.c * 0.0254 * 1e12,
                l.r_dc * 0.0254,
                l.r_ghz * 0.0254
            );
            println!(
                "  loss {:.3} dB/in at 1 GHz, {:.3} at 10 GHz (Df {:.4}, roughness {})",
                l.db_per_in(1e9, td, g.rough_um),
                l.db_per_in(1e10, td, g.rough_um),
                if l.fill_given > 0.0 {
                    l.tan_eff / l.fill_given
                } else {
                    td
                },
                g.rough_um.map_or("none".into(), |r| format!("{r} um"))
            );
            (pic, format!("{} · {w:.2} mil · Z0 {:.1} Ω", g.name, l.z0))
        }
        Some(s) => {
            let (p, pic) = trace_core::field::pair_picture(g, w, s, side).ok_or("solver failed")?;
            println!(
                "pair {w:.2}/{s:.2} mil: Zdiff {:.2} ohm (formula {:.2}), Zcomm {:.2} ohm",
                p.zdiff,
                g.zdiff(w, s),
                p.zcomm
            );
            println!(
                "  Z odd {:.2}, Z even {:.2} ohm; Er eff odd {:.3}, even {:.3}; single Z0 {:.2} ohm",
                p.z_odd, p.z_even, p.e_odd, p.e_even, p.single.z0
            );
            println!(
                "  coupling: near end {:.2} %, far end {:.3} ps/in of rise time",
                100.0 * p.kb,
                // Far-end crosstalk = Kf · delay · dV/dt.
                p.kf * p.single.ps_per_in()
            );
            let alpha_c = p.r_odd_ghz / (2.0 * p.z_odd);
            let alpha_d = PI_ * 1e9 * p.e_odd.sqrt() / 2.998e8
                * (p.tan_odd + (1.0 - p.single.fill_given) * td * p.single.fill);
            println!(
                "  differential loss {:.3} dB/in at 1 GHz (smooth copper)",
                8.686 * (alpha_c + alpha_d) * 0.0254
            );
            (
                pic,
                format!(
                    "{} · {w:.2}/{s:.2} mil · Zdiff {:.1} Ω (odd mode)",
                    g.name, p.zdiff
                ),
            )
        }
    };
    println!("  solved in {:.2} s", t0.elapsed().as_secs_f64());
    if let Some(out) = out {
        std::fs::write(out, pic.svg(900.0, &title))?;
        println!("Wrote {out}");
    }
    Ok(())
}

const PI_: f64 = std::f64::consts::PI;

fn impedance(file: &str, field: bool) -> Res {
    let Design::Board(b) = load(file)? else {
        return Err("impedance needs a board".into());
    };
    let geo = b.layer_geometry();
    println!(
        "{:<14} {:>6} {:>8} {:>8} {:>5}  {:>9} {:>9} {:>9}",
        "layer", "Cu mil", "above", "below", "Er", "50R w", "100R w/s", "ps/in"
    );
    let f = |v: Option<f64>| v.map(|x| format!("{x:.2}")).unwrap_or_else(|| "-".into());
    for g in &geo {
        let w50 = g.width_for(50.0);
        let wd = g.width_for(50.0).map(|w| w * 0.75);
        let s100 = wd.and_then(|w| g.gap_for(w, 100.0));
        println!(
            "{:<14} {:>6.2} {:>8} {:>8} {:>5.2}  {:>9} {:>9} {:>9.0}",
            g.name,
            g.t,
            f(g.above),
            f(g.below),
            g.er,
            f(w50),
            match (wd, s100) {
                (Some(w), Some(s)) => format!("{w:.1}/{s:.1}"),
                _ => "-".into(),
            },
            g.delay_ps_per_in(w50.unwrap_or(5.0))
        );
    }
    let t0 = std::time::Instant::now();
    let rows = b.net_impedance_model(&geo, field);
    if field {
        println!("\nfield solver: {:.1} s", t0.elapsed().as_secs_f64());
        let mut cpw: Vec<_> = rows
            .iter()
            .filter(|r| r.side != [None, None] && r.zdiff.is_none())
            .collect();
        cpw.sort_by(|a, b| b.length.total_cmp(&a.length));
        if !cpw.is_empty() {
            println!("\ntracks with pour beside them (coplanar), longest first");
            println!(
                "{:<28} {:<10} {:>6} {:>13} {:>7} {:>7} {:>8}",
                "net", "layer", "w", "pour gaps", "Z0", "no pour", "length"
            );
            for r in cpw.iter().take(25) {
                let g = &geo[r.layer as usize];
                println!(
                    "{:<28} {:<10} {:>6.2} {:>13} {:>7.1} {:>7.1} {:>8.0}",
                    clip(&b.nets[r.net as usize].name, 28),
                    g.name,
                    r.width,
                    r.side
                        .map(|s| s.map_or("-".into(), |x| format!("{x:.2}")))
                        .join(" / "),
                    r.z0,
                    g.z0_field(r.width),
                    r.length
                );
            }
        }
    }
    let mut pairs: Vec<_> = rows.iter().filter(|r| r.zdiff.is_some()).collect();
    pairs.sort_by(|a, b| b.length.total_cmp(&a.length));
    if !pairs.is_empty() {
        println!("\npair nets (longest runs first)");
        println!(
            "{:<28} {:<10} {:>6} {:>6} {:>7} {:>7} {:>8}",
            "net", "layer", "w", "gap", "Z0", "Zdiff", "length"
        );
        for r in pairs.iter().take(40) {
            println!(
                "{:<28} {:<10} {:>6.2} {:>6.2} {:>7.1} {:>7.1} {:>8.0}",
                clip(&b.nets[r.net as usize].name, 28),
                geo.get(r.layer as usize)
                    .map(|g| g.name.as_str())
                    .unwrap_or("?"),
                r.width,
                r.gap.unwrap_or(0.0),
                r.z0,
                r.zdiff.unwrap_or(0.0),
                r.length
            );
        }
    }
    Ok(())
}

/// Puts in the vias that bring return currents back to their tracks.
fn returns_fix(file: &str, out: &str) -> Res {
    use trace_core::returns::{worst, Break, Map};
    let b = board(file)?;
    let map = Map::new(&b);
    let rows = worst(&b, &map, &Default::default(), &Default::default());
    let all: Vec<&Break> = rows.iter().map(|r| &r.1).collect();
    let (placed, helped) = trace_core::returnfix::Fixer::new(&b, &map).all(&all);
    println!(
        "{} vias, which help at {helped} of {} places",
        placed.vias.len(),
        rows.len()
    );
    save_with(b, &placed, out)?;
    println!("saved {out}");
    Ok(())
}

/// Where the return currents cannot stay under their tracks.
fn returns(file: &str, only: Option<&str>) -> Res {
    let board = board(file)?;
    let map = trace_core::returns::Map::new(&board);
    if !map.any() {
        return Err("no layer of this board is a plane".into());
    }
    let mut rows = Vec::new();
    for (i, n) in board.nets.iter().enumerate() {
        if only.is_some_and(|o| !o.eq_ignore_ascii_case(&n.name)) {
            continue;
        }
        let Some(r) = map.of(&board, i as u32) else {
            continue;
        };
        if only.is_some() && r.breaks.is_empty() {
            println!(
                "{}: the return current stays under the track all along",
                n.name
            );
        }
        let extra = r.breaks.iter().map(|b| b.extra()).fold(0.0, f64::max);
        let lost = r.breaks.iter().filter(|b| b.way.is_none()).count();
        if !r.breaks.is_empty() {
            rows.push((lost, extra, &n.name, r));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    let fixer = trace_core::returnfix::Fixer::new(&board, &map);
    if only.is_none() {
        println!("{} nets whose return current leaves the track", rows.len());
    }
    for (_, _, name, r) in rows.iter().take(40) {
        println!("{name}");
        for b in r.breaks.iter().take(if only.is_some() { 1000 } else { 3 }) {
            println!(
                "    ({:.0}, {:.0}) {}",
                b.from[0],
                b.from[1],
                b.words(&|v| format!("{v:.0} mil"))
            );
            if let Some(f) = fixer.fix(b) {
                let at = |p: &[f64; 2]| format!("({:.0}, {:.0})", p[0], p[1]);
                let what = match &f.cap {
                    Some((p, side)) => format!("a capacitor at {} on the {side:?} side", at(p)),
                    None => {
                        let all: Vec<String> = f.vias.iter().map(at).collect();
                        format!("vias at {}", all.join(" and "))
                    }
                };
                println!("        {what}: {:.0} mil", f.long);
            }
        }
    }
    Ok(())
}

fn drc(file: &str, show: usize) -> Res {
    let b = board(file)?;
    let t = std::time::Instant::now();
    let found = trace_core::drc::check(&b, 5000);
    let took = t.elapsed();
    let mut by_kind: std::collections::BTreeMap<String, Vec<&trace_core::drc::Violation>> =
        Default::default();
    for v in &found {
        by_kind.entry(format!("{:?}", v.kind)).or_default().push(v);
    }
    for (kind, list) in &by_kind {
        println!("{kind}: {}", list.len());
        for v in list.iter().take(show) {
            let layer = v
                .layer
                .and_then(|l| {
                    b.stackup
                        .layers
                        .iter()
                        .filter(|x| x.kind == trace_core::LayerKind::Copper)
                        .nth(l as usize)
                })
                .map(|l| l.name.clone())
                .unwrap_or_default();
            println!(
                "  {:>9.1} {:>9.1}  {:<10} {}",
                v.at[0],
                v.at[1],
                layer,
                trace_core::drc::describe(&b, v)
            );
        }
        if list.len() > show {
            println!("  ... {} more (--all lists them)", list.len() - show);
        }
    }
    println!("{} violations in {:.2} s", found.len(), took.as_secs_f64());
    if !trace_core::rules::has_clearance(&b) {
        println!("The board has no clearance rule: only overlapping nets were looked for.");
    }
    Ok(())
}

fn panel(file: &str, grid: &str, out: &str, opts: &[&str]) -> Res {
    use trace_core::panel::{panelize, PanelSpec, Separation};
    let b = board(file)?;
    let (c, r) = grid
        .to_ascii_lowercase()
        .split_once('x')
        .and_then(|(c, r)| Some((c.trim().parse::<u32>().ok()?, r.trim().parse::<u32>().ok()?)))
        .filter(|&(c, r)| c >= 1 && r >= 1 && c * r <= 400)
        .ok_or("the grid is columns x rows, such as 3x2")?;
    let mut spec = PanelSpec {
        cols: c,
        rows: r,
        ..Default::default()
    };
    let len = |v: Option<&&str>| -> Result<f64, String> {
        v.and_then(|v| Length::parse(v))
            .map(|l| l.mil())
            .ok_or_else(|| "a length such as 2mm or 80mil".to_string())
    };
    let mut i = 0;
    while i < opts.len() {
        match opts[i] {
            "--gap" => {
                spec.gap = len(opts.get(i + 1))?;
                i += 1;
            }
            "--rail" => {
                spec.rail = len(opts.get(i + 1))?;
                i += 1;
            }
            "--tabs" => {
                spec.tabs = opts
                    .get(i + 1)
                    .and_then(|v| v.parse().ok())
                    .ok_or("--tabs takes a number")?;
                i += 1;
            }
            "--vscore" => spec.separation = Separation::VScore,
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let (p, made) = panelize(&b, &spec)?;
    trace_core::file::save(&p, Path::new(out))?;
    println!(
        "{c} x {r} panel, {:.1} x {:.1} mm: {} tabs, {} mouse bite holes{}; saved {out}",
        made.size[0] * 0.0254,
        made.size[1] * 0.0254,
        made.tabs,
        made.bites,
        made.vscore_layer
            .map(|m| format!(", V-score lines on mechanical layer {m}"))
            .unwrap_or_default()
    );
    Ok(())
}

fn stubs(file: &str, out: Option<&str>) -> Res {
    use trace_core::backdrill;
    let mut b = board(file)?;
    let list = backdrill::stubs(&b);
    let ruled: Vec<_> = list.iter().filter(|s| s.limit.is_some()).collect();
    let name = |n: u32| {
        b.nets
            .get(n as usize)
            .map(|n| n.name.as_str())
            .unwrap_or("?")
    };
    let layer = |l: u8| {
        b.stackup
            .copper_layers()
            .nth(l as usize)
            .map(|x| x.name.clone())
            .unwrap_or_else(|| format!("L{}", l + 1))
    };
    println!(
        "{} vias joined by their net, {} on nets with a stub rule",
        list.len(),
        ruled.len()
    );
    let mut long: Vec<_> = ruled
        .iter()
        .filter(|s| {
            let max = s.limit.as_ref().map(|l| l.0).unwrap_or(f64::MAX);
            s.top_left.max(s.bottom_left) > max
        })
        .collect();
    long.sort_by(|a, b| (b.top_left.max(b.bottom_left)).total_cmp(&a.top_left.max(a.bottom_left)));
    println!("{} with a stub longer than allowed:", long.len());
    println!(
        "  {:<28} {:>9} {:>9}  {:<22} {:>7} {:>7}  rule",
        "net", "x", "y", "joins", "above", "below"
    );
    for s in &long {
        let v = &b.geometry.vias[s.via];
        let joins: Vec<String> = s.joins.iter().map(|&l| layer(l)).collect();
        let (max, rule) = s.limit.clone().unwrap_or_default();
        println!(
            "  {:<28} {:>9.1} {:>9.1}  {:<22} {:>7.1} {:>7.1}  {rule} ({max:.1} mil)",
            name(s.net),
            v.at.x.mil(),
            v.at.y.mil(),
            joins.join(", "),
            s.top_left,
            s.bottom_left
        );
    }
    if let Some(out) = out {
        let edits = backdrill::plan(&b);
        for e in &edits {
            e.apply(&mut b);
        }
        let n = b
            .geometry
            .vias
            .iter()
            .filter(|v| v.fab.back_top.is_some() || v.fab.back_bottom.is_some())
            .count();
        // Pours keep clear of the backdrills where they drill through.
        if let Some(e) = trace_core::pour::repour_after(&b, &edits) {
            e.apply(&mut b);
        }
        trace_core::file::save(&b, Path::new(out))?;
        println!(
            "Backdrilled {} vias ({n} in all); saved {out}",
            edits.len() / 2
        );
    }
    Ok(())
}

fn match_nets(file: &str, nets: &str, rest: &[&str]) -> Res {
    use trace_core::bus::{self, TuneOpts};
    use trace_core::route::{TuneShape, TuneStyle};
    let mut b = board(file)?;
    let mut out = None;
    let (mut target, mut amp, mut space) = (None, None, None);
    let mut style = TuneShape::default();
    let mut phase = false;
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let len = |v: Option<&&str>| -> Result<f64, Box<dyn std::error::Error>> {
            let v = v.ok_or(format!("{a} needs a length"))?;
            Ok(Length::parse(v).ok_or(format!("not a length: {v}"))?.mil())
        };
        match a {
            "--target" => target = Some(len(it.next())?),
            "--amp" => amp = Some(len(it.next())?),
            "--space" => space = Some(len(it.next())?),
            "--skew" => phase = true,
            "--style" => {
                let v = it.next().ok_or("--style needs a style")?;
                match v.to_ascii_lowercase().as_str() {
                    // Older names: accordion bumps with that bend.
                    "mitered" => style.round = false,
                    "rounded" => style.round = true,
                    _ => {
                        style.style = TuneStyle::parse(v)
                            .ok_or(format!("unknown style {v} (accordion, trombone, sawtooth)"))?
                    }
                }
            }
            "--bend" => {
                let v = it.next().ok_or("--bend needs miter or arc")?;
                style.round = match v.to_ascii_lowercase().as_str() {
                    "miter" | "mitre" | "mitered" => false,
                    "arc" | "round" | "rounded" | "curve" => true,
                    _ => return Err(format!("--bend {v}: use miter or arc").into()),
                };
            }
            "--miter-angle" => {
                let v = it.next().ok_or("--miter-angle needs degrees")?;
                let d: f64 = v
                    .trim_end_matches("deg")
                    .parse()
                    .map_err(|_| format!("not an angle: {v}"))?;
                if !(10.0..=80.0).contains(&d) {
                    return Err("--miter-angle must be 10 to 80 degrees".into());
                }
                style.angle = d;
            }
            "--bend-size" => {
                let v = it.next().ok_or("--bend-size needs a percentage")?;
                let p: f64 = v
                    .trim_end_matches('%')
                    .parse()
                    .map_err(|_| format!("not a percentage: {v}"))?;
                if !(10.0..=100.0).contains(&p) {
                    return Err("--bend-size must be 10 to 100 %".into());
                }
                style.size = p / 100.0;
            }
            _ if out.is_none() && !a.starts_with("--") => out = Some(a),
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    let mut ids = Vec::new();
    let id = |name: &str| b.nets.iter().position(|n| n.name == name).map(|i| i as u32);
    for name in nets.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        // A differential pair's name stands for both its nets.
        if let Some(d) = b.diff_pairs.iter().find(|d| d.name == name) {
            for leg in [&d.positive, &d.negative] {
                ids.push(id(leg).ok_or(format!("no net {leg}"))?);
            }
            continue;
        }
        ids.push(id(name).ok_or(format!("no net {name}"))?);
    }
    let clearance = trace_core::route::board_clearance(&b);
    let names: Vec<String> = b.nets.iter().map(|n| n.name.clone()).collect();
    let name = |n: u32| names[n as usize].clone();
    let edits = if phase {
        let pairs = bus::pairs_in(&b, &ids);
        if pairs.is_empty() {
            return Err("--skew needs differential pairs (a pair name, or both its nets)".into());
        }
        let mut edits = Vec::new();
        for (p, n) in pairs {
            // Small bumps, as Altium's phase tuning places.
            let w = b
                .geometry
                .tracks
                .iter()
                .find(|t| t.net == Some(p))
                .map_or(5.0, |t| t.width.mil());
            let o = TuneOpts {
                amp: amp.unwrap_or(3.0 * w),
                space,
                clearance,
                shape: style,
            };
            let m = bus::phase_match(&b, (p, n), &o);
            let after = |x: u32| m.nets.iter().find(|t| t.net == x).map_or(0.0, |t| t.after);
            let (bp, bn) = (b.net_length(p).mil(), b.net_length(n).mil());
            let short = if bp < bn { p } else { n };
            println!(
                "  pair {} / {}: skew {:.1} -> {:.1} mil (bumps on {}: {:.1} -> {:.1} mil, {})",
                name(p),
                name(n),
                bp - bn,
                after(p) - after(n),
                name(short),
                bp.min(bn),
                after(short),
                style.label()
            );
            // Pairs are tuned one by one on the board as it stands.
            for e in &m.edits {
                e.apply(&mut b);
            }
            trace_core::connectivity::analyse(&mut b);
            edits.extend(m.edits);
        }
        edits
    } else {
        let o = TuneOpts {
            amp: amp.unwrap_or(40.0),
            space,
            clearance,
            shape: style,
        };
        let m = bus::match_lengths(&b, &ids, target, &o);
        for &(p, n) in &m.pairs {
            println!(
                "  pair {} / {}: tuned together, mean {:.1} mil, skew {:.1} mil",
                name(p),
                name(n),
                m.length_of(p),
                m.nets.iter().find(|t| t.net == p).map_or(0.0, |t| t.after)
                    - m.nets.iter().find(|t| t.net == n).map_or(0.0, |t| t.after)
            );
        }
        println!("Target {:.1} mil ({})", m.target, style.label());
        for t in &m.nets {
            let short = m.target - m.length_of(t.net);
            println!(
                "  {:<28} {:>9.1} -> {:>9.1}{}",
                name(t.net),
                t.before,
                t.after,
                if short > 1.0 {
                    format!("  ({short:.1} mil short: no room for meanders)")
                } else {
                    String::new()
                }
            );
        }
        for e in &m.edits {
            e.apply(&mut b);
        }
        m.edits
    };
    if let Some(out) = out {
        if let Some(e) = trace_core::pour::repour_after(&b, &edits) {
            e.apply(&mut b);
        }
        trace_core::connectivity::analyse(&mut b);
        trace_core::file::save(&b, Path::new(out))?;
        println!("Saved {out}");
    }
    Ok(())
}

fn pin_delay(file: &str, part: &str, rest: &[&str]) -> Res {
    use trace_core::pindelay;
    let mut b = board(file)?;
    let at = (b.components.iter())
        .position(|c| c.designator.eq_ignore_ascii_case(part))
        .ok_or(format!("no part {part}"))?;
    if let [list, out, more @ ..] = rest {
        let to = pindelay::read(&std::fs::read_to_string(list)?)?;
        // (A connector's columns are alike, every other one; a chip's not.)
        let to = match more {
            [] => to,
            ["columns"] => pindelay::every_other(&b, at, &to),
            _ => return Err("only `columns` can follow".into()),
        };
        let (edit, missing) = pindelay::set(&b, at, &to);
        if missing.len() == to.len() {
            return Err(format!("{part} has none of the pins in {list}").into());
        }
        if !missing.is_empty() {
            println!("no pin {}", missing.join(", "));
        }
        if let Some(e) = edit {
            e.apply(&mut b);
        }
        trace_core::connectivity::analyse(&mut b);
        trace_core::file::save(&b, Path::new(out))?;
        println!("{} pins set; saved {out}", to.len() - missing.len());
    } else if !rest.is_empty() {
        return Err("a file of delays, and the board to write".into());
    }
    for (n, net, ps) in pindelay::of_part(&b, at) {
        let net = net.and_then(|n| b.nets.get(n as usize));
        println!(
            "{n:<6} {ps:>7.2} ps  {:>8.2} mm  {}",
            net.map_or(0.0, |n| n.total_length().mm()),
            net.map_or("", |n| n.name.as_str())
        );
    }
    Ok(())
}

fn sim(file: &str, from: &str, to: &str, rest: &[&str]) -> Res {
    use trace_core::ibis::{self, Corner};
    use trace_core::sim::{self, End, Pins, Setup, Term};
    let b = board(file)?;
    let mut opt: std::collections::HashMap<&str, &str> = Default::default();
    let mut out = None;
    let mut single = false;
    let (mut lossless, mut quiet, mut formulas) = (false, false, false);
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        match a {
            "--single" => single = true,
            "--lossless" => lossless = true,
            "--no-xtalk" => quiet = true,
            "--formulas" => formulas = true,
            _ if a.starts_with("--") => {
                let v = it.next().ok_or(format!("{a} needs a value"))?;
                opt.insert(a, v);
            }
            _ => out = Some(a),
        }
    }
    let part = |s: &str| -> Result<(String, String), String> {
        let (d, p) = s.split_once('.').ok_or(format!(
            "{s}: give the pin as designator.pin, such as U1.A5"
        ))?;
        Ok((d.to_string(), p.to_string()))
    };
    let ((dd, dp), (rd, rp)) = (part(from)?, part(to)?);
    let pad = |d: &str, p: &str| sim::find_pad(&b, d, p).ok_or(format!("no pad {p} on {d}"));
    let (dpad, rpad) = (pad(&dd, &dp)?, pad(&rd, &rp)?);
    let ibs = opt.get("--ibis").ok_or("--ibis file.ibs is needed")?;
    let fd = ibis::load(Path::new(ibs))?;
    let fr = match opt.get("--rx-ibis") {
        Some(p) => ibis::load(Path::new(p))?,
        None => fd.clone(),
    };
    let (dm, dpkg) = sim::pin_model(&fd, &dp, opt.get("--model").copied(), true)?;
    let (rm, rpkg) = sim::pin_model(&fr, &rp, opt.get("--rx-model").copied(), false)?;
    let corner = match opt.get("--corner").copied().unwrap_or("typ") {
        "min" | "slow" => Corner::Min,
        "max" | "fast" => Corner::Max,
        _ => Corner::Typ,
    };
    let rate = match opt.get("--rate") {
        Some(r) => ibis::num(r).ok_or(format!("not a rate: {r}"))?,
        None => 1e9,
    };
    let term = match opt.get("--term").copied() {
        None | Some("none") => Term::None,
        Some(t) if t.ends_with("diff") => Term::Across(
            ibis::num(t.trim_end_matches("diff")).ok_or(format!("not a resistance: {t}"))?,
        ),
        Some(t) => {
            let (r, v) = t.split_once('@').unwrap_or((t, "0"));
            Term::ToRef {
                r: ibis::num(r).ok_or(format!("not a resistance: {r}"))?,
                v: ibis::num(v).ok_or(format!("not a voltage: {v}"))?,
            }
        }
    };
    let (dn, rn) = if single {
        (None, None)
    } else {
        (sim::partner_pad(&b, dpad), sim::partner_pad(&b, rpad))
    };
    let pins = Pins {
        driver: dpad,
        receiver: rpad,
        driver_n: dn,
        receiver_n: rn.filter(|_| dn.is_some()),
    };
    let setup = Setup {
        corner,
        rate,
        bits: opt
            .get("--bits")
            .map(|v| v.parse())
            .transpose()?
            .unwrap_or(160),
        term,
        loss: if lossless {
            None
        } else {
            let mut l = sim::Loss::default();
            if let Some(d) = opt.get("--df") {
                l.tan_d = d.parse().map_err(|_| format!("not a loss tangent: {d}"))?;
                l.stackup_df = false;
            }
            if let Some(r) = opt.get("--rough") {
                let um = ibis::num(r.trim_end_matches("um").trim_end_matches('u'))
                    .ok_or(format!("not a roughness: {r}"))?;
                l.rough_um = um;
                l.stackup_rough = false;
            }
            Some(l)
        },
        crosstalk: !quiet,
        field: !formulas,
    };
    let t0 = std::time::Instant::now();
    let run = sim::simulate(
        &b,
        pins,
        End {
            model: dm,
            pkg: dpkg,
        },
        End {
            model: rm,
            pkg: rpkg,
        },
        &setup,
    )?;
    let net = |p: usize| {
        b.geometry.pads[p]
            .net
            .map_or("?".to_string(), |n| b.nets[n as usize].name.clone())
    };
    let what = match pins.driver_n {
        Some(n) => format!("pair {} / {}", net(dpad), net(n)),
        None => net(dpad),
    };
    println!(
        "{what}: {} ({}) to {} ({}), {} at {:.3} Gb/s",
        from,
        dm.name,
        to,
        rm.name,
        corner.label(),
        rate / 1e9
    );
    println!(
        "  route delay {:.1} ps, driver switching {:.0}/{:.0} ps, step {:.2} ps ({:.2} s)",
        run.delay * 1e12,
        run.switch.0 * 1e12,
        run.switch.1 * 1e12,
        run.dt * 1e12,
        t0.elapsed().as_secs_f64()
    );
    let e = &run.eye;
    println!(
        "  eye height {:.3} V (ones from {:.3} V, zeros to {:.3} V), width {:.1} ps = {:.0} % of {:.1} ps",
        e.height,
        e.high,
        e.low,
        e.width * 1e12,
        e.width / e.ui * 100.0,
        e.ui * 1e12
    );
    match &setup.loss {
        Some(_) => println!(
            "  loss {:.2} dB at {:.2} GHz (Nyquist); {}",
            run.loss_db,
            rate / 2e9,
            run.materials
        ),
        None => println!("  lossless lines"),
    }
    if let Some(q) = &run.quiet {
        println!(
            "  crosstalk: peak {:.1} mV at the receiver; without it the eye is {:.3} V, {:.0} % UI",
            run.noise * 1e3,
            q.height,
            q.width / q.ui * 100.0
        );
    }
    for a in &run.aggressors {
        println!(
            "    aggressor {} from {}{}: {:.0} mil beside, Kb {:.3}",
            a.net,
            a.from,
            if a.inverted { " (inverted)" } else { "" },
            a.coupled,
            a.kb
        );
    }
    for n in &run.notes {
        println!("  {n}");
    }
    if let Some(out) = out {
        std::fs::write(out, sim::svg(&run, &format!("{what}: {from} to {to}")))?;
        println!("Saved {out}");
    }
    Ok(())
}

/// Parses a current such as `5A`, `500mA` or `2.5`.
fn amps(s: &str) -> Option<f64> {
    let t = s.trim().to_ascii_lowercase();
    if let Some(v) = t.strip_suffix("ma") {
        return v.trim().parse::<f64>().ok().map(|v| v / 1000.0);
    }
    t.strip_suffix('a').unwrap_or(&t).trim().parse().ok()
}

/// 100k, 1G, 10m, 20n, 4.7u: a number with an SI prefix.
fn si(v: &str) -> Option<f64> {
    let t = v
        .trim()
        .trim_end_matches(['H', 'F', 'z', 'Ω', 'A', 'V'])
        .trim_end_matches('H');
    let (num, k) = match t.chars().last()? {
        'G' => (&t[..t.len() - 1], 1e9),
        'M' => (&t[..t.len() - 1], 1e6),
        'k' | 'K' => (&t[..t.len() - 1], 1e3),
        'm' => (&t[..t.len() - 1], 1e-3),
        'u' => (&t[..t.len() - 1], 1e-6),
        'n' => (&t[..t.len() - 1], 1e-9),
        'p' => (&t[..t.len() - 1], 1e-12),
        _ => (t, 1.0),
    };
    num.trim().parse::<f64>().ok().map(|x| x * k)
}

fn pdn_cmd(file: &str, net: &str, rest: &[&str]) -> Res {
    use trace_core::pdn::{self, farads_text, hz_text, ohm_text};
    let b = board(file)?;
    let find_net = |n: &str| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(b.nets
            .iter()
            .position(|x| x.name == n || x.name.eq_ignore_ascii_case(n))
            .ok_or(format!("no net {n}"))? as u32)
    };
    let part = |d: &str| -> Result<usize, Box<dyn std::error::Error>> {
        Ok(b.components
            .iter()
            .position(|c| c.designator.eq_ignore_ascii_case(d))
            .ok_or(format!("no part {d}"))?)
    };
    let mut s = pdn::Setup::new(find_net(net)?);
    let (mut opt, mut csv, mut svg) = (false, None, None);
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let mut val = || it.next().copied().ok_or(format!("{a} needs a value"));
        let mut num = |what: &str| -> Result<f64, Box<dyn std::error::Error>> {
            let v = val()?;
            Ok(si(v).ok_or(format!("{a}: not {what}: {v}"))?)
        };
        match a {
            "--ground" => s.ground = Some(find_net(val()?)?),
            "--volts" => s.volts = Some(num("a voltage")?),
            "--ripple" => s.ripple_pct = num("a percentage")?,
            "--amps" => s.amps = num("a current")?,
            "--target" => s.target = Some(num("an impedance")?),
            "--band" => s.target_fmax = num("a frequency")?,
            "--fmin" => s.fmin = num("a frequency")?,
            "--fmax" => s.fmax = num("a frequency")?,
            "--points" => s.points = num("a count")? as usize,
            "--cell" => s.cell_mil = num("a length in mil")?,
            "--vrm-r" => s.vrm_r = num("a resistance")?,
            "--vrm-l" => s.vrm_l = num("an inductance")?,
            "--via" => s.via_drill_mil = num("a drill in mil")?,
            "--vrm" => s.vrm = Some(part(val()?)?),
            "--loads" => {
                s.loads = val()?
                    .split(',')
                    .map(|d| part(d.trim()))
                    .collect::<Result<_, _>>()?
            }
            "--optimise" | "--optimize" => opt = true,
            "--no-assume" => s.assume = false,
            "--add" => s.spares = num("a count")? as usize,
            "--die-c" => {
                let c = num("a capacitance")?;
                s.die = Some(pdn::OnChip {
                    farads: c,
                    ..s.die.unwrap_or(pdn::OnChip::new(c))
                })
            }
            "--die-r" => {
                let r = num("a resistance")?;
                let d = s.die.get_or_insert(pdn::OnChip::new(0.0));
                d.esr = r;
            }
            "--pkg-l" => {
                let l = num("an inductance")?;
                let d = s.die.get_or_insert(pdn::OnChip::new(0.0));
                d.pkg_l = l;
            }
            "--csv" => csv = Some(val()?.to_string()),
            a if a.to_ascii_lowercase().ends_with(".svg") => svg = Some(a.to_string()),
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    if s.die.is_some_and(|d| d.farads <= 0.0) {
        return Err("--die-r and --pkg-l need --die-c".into());
    }
    if !(s.fmin > 0.0 && s.fmax > s.fmin) {
        return Err("the sweep needs 0 < fmin < fmax".into());
    }
    let t = std::time::Instant::now();
    let m = pdn::model(&b, &s)?;
    let des = |i: usize| b.components[i].designator.as_str();
    let c = &m.cavity;
    println!(
        "{}: plane pair {} over {} ({}), {:.2} mil, εr {:.2}, tanδ {:.3}; {:.2} in², {:.2} nF; {} cells of {:.0} mil; solved in {:.1} s",
        b.nets[s.net as usize].name,
        c.power_layer,
        c.ground_layer,
        c.ground_net,
        c.d_mil,
        c.er,
        c.tan_d,
        c.area_in2,
        c.farads * 1e9,
        c.nodes,
        c.cell_mil,
        t.elapsed().as_secs_f64()
    );
    let mut kinds: std::collections::BTreeMap<(i64, &str), usize> = Default::default();
    for d in m.decaps.iter().filter(|d| !d.spare) {
        *kinds
            .entry(((d.model.farads * 1e15).round() as i64, d.package.label()))
            .or_default() += 1;
    }
    let list: Vec<String> = kinds
        .iter()
        .rev()
        .map(|((f, p), n)| format!("{n} × {} {p}", farads_text(*f as f64 / 1e15)))
        .collect();
    println!(
        "Capacitors: {} ({}); regulator {}",
        m.decaps.iter().filter(|d| !d.spare).count(),
        if list.is_empty() {
            "none".into()
        } else {
            list.join(", ")
        },
        m.vrm.map_or("none".to_string(), |v| if m.vrm_bead {
            format!("fed by {} (bead)", des(v))
        } else {
            des(v).to_string()
        })
    );
    for n in &m.notes {
        println!("  note: {n}");
    }
    match m.target {
        Some(t) => println!("Target: {} up to {}", ohm_text(t), hz_text(m.band)),
        None => println!("Target: none (give --volts and --amps, or --target)"),
    }
    let curves = m.evaluate(&m.as_built());
    // Decade points and the worst.
    let mut marks: Vec<usize> = Vec::new();
    let mut f = 10f64.powf(s.fmin.log10().ceil());
    while f <= s.fmax * 1.0001 {
        if let Some(i) = m.freqs.iter().position(|&x| x >= f * 0.999) {
            marks.push(i);
        }
        f *= 10.0;
    }
    print!("{:12}", "|Z| at");
    for &i in &marks {
        print!("{:>12}", hz_text(m.freqs[i]));
    }
    println!();
    for (l, c) in curves.iter().enumerate() {
        print!("{:12}", des(m.loads[l]));
        for &i in &marks {
            print!("{:>12}", ohm_text(c[i]));
        }
        let (fi, z) = c
            .iter()
            .enumerate()
            .fold((0, 0.0), |b, (i, &v)| if v > b.1 { (i, v) } else { b });
        println!("   peak {} at {}", ohm_text(z), hz_text(m.freqs[fi]));
    }
    if let Some((r, f, l)) = m.worst(&curves) {
        let bands: Vec<String> = m
            .over(&curves)
            .iter()
            .map(|(a, b)| trace_core::pdn::band_text(*a, *b))
            .collect();
        if r <= 1.0 {
            println!(
                "Under the target everywhere (worst {r:.2}× at {} at {}).",
                hz_text(f),
                des(m.loads[l])
            );
        } else {
            println!(
                "Over the target: worst {r:.2}× at {} at {}; over at {}",
                hz_text(f),
                des(m.loads[l]),
                bands.join(", ")
            );
        }
    }
    if let Some(path) = &csv {
        let mut out = String::from("freq_hz");
        for &l in &m.loads {
            out.push_str(&format!(",{}", des(l)));
        }
        out.push_str(",target\n");
        for (fi, f) in m.freqs.iter().enumerate() {
            out.push_str(&format!("{f}"));
            for c in &curves {
                out.push_str(&format!(",{}", c[fi]));
            }
            out.push_str(&format!(",{}\n", m.target.unwrap_or(f64::NAN)));
        }
        std::fs::write(path, out)?;
        println!("wrote {path}");
    }
    let title = format!("{} impedance", b.nets[s.net as usize].name);
    if !opt {
        if let Some(path) = &svg {
            std::fs::write(path, pdn::svg(&m, &curves, None, &title))?;
            println!("wrote {path}");
        }
    }
    if opt {
        let t = std::time::Instant::now();
        let plan = pdn::optimise(&m, &m.as_built());
        if let Some(path) = &svg {
            let tried = m.evaluate(&plan.caps);
            std::fs::write(path, pdn::svg(&m, &curves, Some(&tried), &title))?;
            println!("wrote {path}");
        }
        println!(
            "Optimised in {:.1} s: {}",
            t.elapsed().as_secs_f64(),
            plan.summary()
        );
        for ch in &plan.changes {
            let d = &m.decaps[ch.decap];
            let text =
                |c: Option<pdn::CapModel>| c.map_or("off".to_string(), |c| farads_text(c.farads));
            println!(
                "  {:8} {:5}  {} -> {}",
                d.designator,
                d.package.label(),
                text(ch.from),
                text(ch.to)
            );
        }
    }
    Ok(())
}

fn ir(file: &str, net: &str, rest: &[&str]) -> Res {
    use trace_core::pi;
    let b = board(file)?;
    let id = b
        .nets
        .iter()
        .position(|n| n.name == net || n.name.eq_ignore_ascii_case(net))
        .ok_or(format!("no net {net}"))? as u32;
    let part = |d: &str| -> Result<usize, Box<dyn std::error::Error>> {
        Ok(b.components
            .iter()
            .position(|c| c.designator.eq_ignore_ascii_case(d))
            .ok_or(format!("no part {d}"))?)
    };
    let (mut source, mut volts, mut total, mut plating) = (None, 1.0, 1.0, 0.8);
    let mut loads: Vec<(usize, f64)> = Vec::new();
    let mut out = None;
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let mut val = || it.next().copied().ok_or(format!("{a} needs a value"));
        match a {
            "--source" => source = Some(part(val()?)?),
            "--volts" => {
                let v = val()?;
                volts = v
                    .trim_end_matches(['V', 'v'])
                    .parse()
                    .map_err(|_| format!("not a voltage: {v}"))?
            }
            "--total" => {
                let v = val()?;
                total = amps(v).ok_or(format!("not a current: {v}"))?
            }
            "--plating" => {
                let v = val()?;
                plating = Length::parse(v).ok_or(format!("not a length: {v}"))?.mil()
            }
            "--load" => {
                let v = val()?;
                let (d, i) = v
                    .split_once('=')
                    .ok_or(format!("--load wants PART=AMPS, not {v}"))?;
                loads.push((part(d)?, amps(i).ok_or(format!("not a current: {i}"))?));
            }
            _ if out.is_none() && !a.starts_with("--") => out = Some(a),
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    let source = match source {
        Some(s) => s,
        None => {
            pi::guess_source(&b, id).ok_or("no likely source on the net: name one with --source")?
        }
    };
    let guessed = loads.is_empty();
    if guessed {
        // Share the total among the other parts by their pad count.
        let parts = pi::default_loads(&b, id, source);
        let pads: usize = parts.iter().map(|p| p.1).sum();
        if pads == 0 {
            return Err("no other parts on the net to load it".into());
        }
        loads = parts
            .iter()
            .map(|p| (p.0, total * p.1 as f64 / pads as f64))
            .collect();
    }
    let mut setup = pi::Setup::new(id, source, volts);
    setup.loads = loads;
    setup.plating_mil = plating;
    let t = std::time::Instant::now();
    let r = pi::solve(&b, &setup)?;
    let des = |i: usize| b.components[i].designator.as_str();
    println!(
        "{}: {:.3} V from {}, {:.3} A into {} loads{}",
        b.nets[id as usize].name,
        volts,
        des(source),
        r.loads.iter().map(|l| l.amps).sum::<f64>(),
        r.loads.len(),
        if guessed {
            " (shared by pad count)"
        } else {
            ""
        }
    );
    println!(
        "Grid {:.2} mil, {} x {} cells, {} vias carrying current; solved in {:.1} s",
        r.cell,
        r.cols,
        r.rows,
        r.vias,
        t.elapsed().as_secs_f64()
    );
    println!(
        "  {:<12} {:>8} {:>10} {:>10} {:>9}",
        "Load", "A", "V min", "V mean", "drop mV"
    );
    let mut rows: Vec<_> = r.loads.iter().collect();
    rows.sort_by(|a, b| a.v_min.total_cmp(&b.v_min));
    let hidden = rows.len().saturating_sub(20);
    for l in rows.into_iter().take(20) {
        if l.connected {
            println!(
                "  {:<12} {:>8.3} {:>10.4} {:>10.4} {:>9.2}",
                des(l.part),
                l.amps,
                l.v_min,
                l.v_mean,
                (volts - l.v_min) * 1000.0
            );
        } else {
            println!(
                "  {:<12} {:>8.3}   not joined to the source on this net",
                des(l.part),
                l.amps
            );
        }
    }
    if hidden > 0 {
        println!("  ... and {hidden} more with less drop");
    }
    println!(
        "Largest drop {:.2} mV ({:.2}%), copper loss {:.1} mW",
        r.max_drop * 1000.0,
        r.max_drop / volts * 100.0,
        r.loss_w * 1000.0
    );
    if let Some((p, a)) = r.worst_via {
        println!("Busiest via at ({:.0}, {:.0}) mil: {:.3} A", p[0], p[1], a);
    }
    if let Some((p, a, j)) = r.worst_track {
        println!(
            "Densest track at ({:.0}, {:.0}) mil: {:.3} A, {:.1} A/mm2",
            p[0], p[1], a, j
        );
    }
    for n in &r.notes {
        println!("Note: {n}");
    }
    if let Some(out) = out {
        // Marks: the source and each load at the middle of its pads.
        let mid = |part: usize| -> Option<[f64; 2]> {
            let ps: Vec<_> = b
                .geometry
                .pads
                .iter()
                .filter(|p| p.component == Some(part as u32) && p.net == Some(id))
                .map(|p| [p.at.x.mil(), p.at.y.mil()])
                .collect();
            (!ps.is_empty()).then(|| {
                let n = ps.len() as f64;
                [
                    ps.iter().map(|p| p[0]).sum::<f64>() / n,
                    ps.iter().map(|p| p[1]).sum::<f64>() / n,
                ]
            })
        };
        let mut marks = Vec::new();
        if let Some(p) = mid(source) {
            marks.push((p, format!("{} (source)", des(source))));
        }
        let mut heavy: Vec<_> = r.loads.iter().collect();
        heavy.sort_by(|a, b| b.amps.total_cmp(&a.amps));
        for l in heavy.into_iter().take(12) {
            if let Some(p) = mid(l.part) {
                marks.push((p, des(l.part).to_string()));
            }
        }
        let path = Path::new(out);
        let stem = path.with_extension("");
        for m in &r.maps {
            let f = if r.maps.len() == 1 {
                path.to_path_buf()
            } else {
                let safe: String = m
                    .name
                    .chars()
                    .map(|c| if c.is_alphanumeric() { c } else { '_' })
                    .collect();
                PathBuf::from(format!("{}-{safe}.svg", stem.display()))
            };
            let title = format!("{} on {}", b.nets[id as usize].name, m.name);
            std::fs::write(&f, r.svg(m, 1200.0, &title, &marks))?;
            println!("Saved {}", f.display());
        }
    }
    Ok(())
}

fn pairsize(file: &str, layer: &str, rest: &[&str]) -> Res {
    use trace_core::pairopt::{self, PairGoal};
    let b = board(file)?;
    let geo = b.layer_geometry();
    let g = layer
        .parse::<usize>()
        .ok()
        .and_then(|n| geo.get(n.checked_sub(1)?))
        .or_else(|| geo.iter().find(|g| g.name.eq_ignore_ascii_case(layer)))
        .ok_or_else(|| {
            format!(
                "no copper layer {layer}; layers: {}",
                geo.iter()
                    .map(|g| g.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
    let mut goal = PairGoal::new(100.0);
    if let Some(w) = trace_core::route::board_min_width(&b) {
        goal.w_min = w.max(1.0);
    }
    goal.s_min = trace_core::route::board_clearance(&b).clamp(2.0, 20.0);
    let mut next_max = 2.0;
    let mut it = rest.iter();
    let num = |x: Option<&&str>, what: &str| -> Result<f64, String> {
        let x = x.ok_or(format!("{what} needs a value"))?;
        x.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
            .parse()
            .map_err(|_| format!("not a number: {x}"))
    };
    while let Some(&a) = it.next() {
        match a {
            "--zdiff" => goal.zdiff = num(it.next(), a)?,
            "--wmin" => goal.w_min = num(it.next(), a)?,
            "--wmax" => goal.w_max = num(it.next(), a)?,
            "--gap" => goal.s_min = num(it.next(), a)?,
            "--ghz" => goal.f = num(it.next(), a)? * 1e9,
            "--next" => goal.neighbour = Some(num(it.next(), a)?),
            "--xtalk" => next_max = num(it.next(), a)?,
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    println!(
        "{}: {:.0} Ω pairs, tracks {:.2} to {:.2} mil, gap at least {:.2} mil, loss at {:.1} GHz",
        g.name,
        goal.zdiff,
        goal.w_min,
        goal.w_max,
        goal.s_min,
        goal.f / 1e9
    );
    let opts = pairopt::pair_options(g, &goal);
    if opts.is_empty() {
        return Err("no width in that range reaches the target with the gap allowed".into());
    }
    let best = pairopt::best(&opts, next_max, None);
    println!(
        "{:>7} {:>7} {:>7} {:>9} {:>8} {:>8} {:>8} {:>7} {:>7} {:>7} {:>6}",
        "width",
        "gap",
        "Zdiff",
        "dB/in",
        "copper",
        "diel",
        "ps/in",
        "NEXT%",
        "FEXT%",
        "span",
        "etch"
    );
    for (i, o) in opts.iter().enumerate() {
        println!(
            "{:>7.2} {:>7.2} {:>7.1} {:>9.3} {:>8.3} {:>8.3} {:>8.1} {:>7.2} {:>7.2} {:>7.1} {:>6.1}{}",
            o.w,
            o.s,
            o.zdiff,
            o.loss,
            o.loss_cu,
            o.loss_diel,
            o.delay,
            o.next,
            o.fext,
            o.span,
            o.etch,
            if Some(i) == best { "  <- best" } else { "" }
        );
    }
    if best.is_none() {
        println!("None keeps crosstalk under {next_max} %.");
    }
    Ok(())
}

fn smith(args: &[&str]) -> Res {
    use trace_core::smith;
    let mut files = Vec::new();
    let mut params = vec![(1, 1)];
    let mut markers: Vec<f64> = Vec::new();
    let mut out: Option<String> = None;
    let mut it = args.iter();
    while let Some(&a) = it.next() {
        match a {
            "--param" => {
                let x = it.next().ok_or("--param needs S11 or similar")?;
                params = x
                    .split(',')
                    .map(|p| smith::parse_param(p).ok_or(format!("not an S-parameter: {p}")))
                    .collect::<Result<_, _>>()?;
            }
            "--markers" => {
                let x = it.next().ok_or("--markers needs GHz")?;
                markers = x
                    .trim_end_matches(['G', 'g', 'H', 'h', 'z'])
                    .split(',')
                    .map(|f| {
                        f.trim()
                            .parse()
                            .map_err(|_| format!("not a frequency: {f}"))
                    })
                    .collect::<Result<_, _>>()?;
            }
            "-o" => out = Some(it.next().ok_or("-o needs a file")?.to_string()),
            _ if a.starts_with('-') => return Err(format!("unknown option {a}").into()),
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        return Err("smith needs a Touchstone file".into());
    }
    let mut curves = Vec::new();
    let mut z0 = 50.0;
    for f in &files {
        let n = trace_core::touchstone::read(Path::new(f))?;
        z0 = n.z_ref;
        let stem = Path::new(f)
            .file_stem()
            .map_or(f.to_string(), |s| s.to_string_lossy().into_owned());
        for &(i, j) in &params {
            curves.push(smith::from_network(&n, i, j, &format!("{stem} S{i}{j}"))?);
        }
    }
    if markers.is_empty() {
        if let Some(c) = curves.first() {
            let p = &c.points;
            if !p.is_empty() {
                markers = vec![p[0].0, p[p.len() / 2].0, p[p.len() - 1].0];
            }
        }
    }
    for c in &curves {
        println!("{}:", c.name);
        for &f in &markers {
            if let Some(g) = smith::at(c, f) {
                println!("  {}", smith::read(g, f, z0).text());
            }
        }
    }
    let out = out.unwrap_or_else(|| {
        let stem = Path::new(files[0])
            .file_stem()
            .map_or("smith".into(), |s| s.to_string_lossy().into_owned());
        format!("{stem}_smith.svg")
    });
    let title = files
        .iter()
        .map(|f| {
            Path::new(f)
                .file_name()
                .map_or(f.to_string(), |s| s.to_string_lossy().into_owned())
        })
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(&out, smith::svg(&curves, &markers, z0, &title))?;
    println!("Saved {out}");
    Ok(())
}

fn sparam_check(files: &[&str]) -> Res {
    let mut bad = false;
    for f in files {
        let n = trace_core::touchstone::read(Path::new(f))?;
        let c = n.checks();
        println!(
            "{f}: {} ports, {} points, {:.3} to {:.3} GHz",
            n.ports,
            n.f.len(),
            n.f.first().copied().unwrap_or(0.0),
            n.f.last().copied().unwrap_or(0.0)
        );
        for line in c.report().lines() {
            println!("  {line}");
        }
        bad |= !(c.passive() && c.causal());
    }
    if bad {
        std::process::exit(1);
    }
    Ok(())
}

fn cascade(load: &str, rest: &[&str]) -> Res {
    use trace_core::fdtd::Cx;
    use trace_core::touchstone::{self, Network};
    enum Stage {
        File(String, Network),
        Line(f64, f64, f64, f64),
    }
    let ld = touchstone::read(std::path::Path::new(load))?;
    if ld.ports != 1 {
        return Err("the load must be a one-port (.s1p)".into());
    }
    let mut stages = Vec::new();
    let mut z_print = None;
    let mut step = None;
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        match a {
            "--line" => {
                let x = it.next().ok_or("--line needs Z@length[@Eeff[@dB/in]]")?;
                // The length takes mil (the default), mm, um or in.
                let v: Vec<f64> = x
                    .split('@')
                    .enumerate()
                    .map(|(k, p)| {
                        if k == 1 {
                            trace_core::Length::parse(p).map(|l| l.mil())
                        } else {
                            p.parse::<f64>().ok()
                        }
                    })
                    .collect::<Option<_>>()
                    .ok_or_else(|| format!("not Z@length@Eeff@dB/in: {x}"))?;
                if v.len() < 2 {
                    return Err(format!("--line needs Z@length: {x}").into());
                }
                stages.push(Stage::Line(
                    v[0],
                    v[1],
                    v.get(2).copied().unwrap_or(4.0),
                    v.get(3).copied().unwrap_or(0.0),
                ));
            }
            "--ref" => {
                z_print = Some(
                    it.next()
                        .and_then(|r| r.parse::<f64>().ok())
                        .ok_or("--ref needs ohms")?,
                )
            }
            "--step" => {
                step = Some(
                    it.next()
                        .and_then(|r| r.parse::<f64>().ok())
                        .ok_or("--step needs GHz")?,
                )
            }
            _ if !a.starts_with("--") => {
                let n = touchstone::read(std::path::Path::new(a))?;
                if n.ports != 2 {
                    return Err(format!("{a}: stages must be two-ports (.s2p)").into());
                }
                stages.push(Stage::File(a.to_string(), n));
            }
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    let zr = z_print.unwrap_or_else(|| {
        stages
            .iter()
            .find_map(|s| match s {
                Stage::File(_, n) => Some(n.z_ref),
                _ => None,
            })
            .unwrap_or(ld.z_ref)
    });
    // The band all files share.
    let (mut lo, mut hi) = (ld.f[0], *ld.f.last().unwrap());
    for s in &stages {
        if let Stage::File(_, n) = s {
            lo = lo.max(n.f[0]);
            hi = hi.min(*n.f.last().unwrap());
        }
    }
    if hi <= lo {
        return Err("the files share no frequencies".into());
    }
    println!("Load {load} ({} Ω reference in the file)", ld.z_ref);
    for (i, s) in stages.iter().enumerate() {
        match s {
            Stage::File(p, n) => println!("  stage {}: {p} ({} Ω)", i + 1, n.z_ref),
            Stage::Line(z, l, e, db) => println!(
                "  stage {}: line {z} Ω, {l} mil, Eeff {e}, {db} dB/in",
                i + 1
            ),
        }
    }
    println!("Return loss in a {zr} Ω reference, from the first stage's input:");
    println!(
        "{:>9} {:>14} {:>10} {:>18} {:>10}",
        "GHz", "load Z (Ω)", "load dB", "input Z (Ω)", "input dB"
    );
    let dstep = step.unwrap_or(((hi - lo) / 20.0).max(0.01));
    let mut f = lo.max(dstep.min(hi));
    while f <= hi + 1e-9 {
        let zl = ld.impedance(f).ok_or("load outside its band")?;
        let mut z = zl;
        for s in stages.iter().rev() {
            z = match s {
                Stage::File(_, n) => {
                    let m = n.at(f).ok_or("stage outside its band")?;
                    touchstone::input_impedance(&m, n.z_ref, z)
                }
                Stage::Line(zc, l, e, db) => {
                    let m = touchstone::line(*zc, *e, *l, *db, f, zr);
                    touchstone::input_impedance(&m, zr, z)
                }
            };
        }
        let fmt = |z: Cx| format!("{:.1}{:+.1}j", z.re, z.im);
        println!(
            "{f:9.3} {:>14} {:10.2} {:>18} {:10.2}",
            fmt(zl),
            touchstone::z_to_gamma(zl, zr).db(),
            fmt(z),
            touchstone::z_to_gamma(z, zr).db()
        );
        f += dstep;
    }
    Ok(())
}

fn stackup(file: &str, out: Option<&str>) -> Res {
    let b = board(file)?;
    let text = trace_core::stackfile::write(&b.stackup);
    match out {
        Some(o) => {
            std::fs::write(o, &text)?;
            println!("Wrote {o}");
        }
        None => print!("{text}"),
    }
    Ok(())
}

fn validate(rest: &[&str]) -> Res {
    use trace_core::validate;
    let quick = rest.contains(&"--quick");
    let mut c = validate::field_checks();
    c.extend(validate::ir_checks());
    let t = std::time::Instant::now();
    c.extend(validate::thermal_checks());
    eprintln!("  thermal checks: {:.0} s", t.elapsed().as_secs_f64());
    if !quick {
        let t = std::time::Instant::now();
        let last = std::cell::Cell::new(-1i32);
        c.extend(validate::via_checks(&|p| {
            let pc = (p * 100.0) as i32 / 5 * 5;
            if pc > last.get() {
                last.set(pc);
                eprint!("\r  3D checks… {pc}%");
            }
        }));
        eprintln!("\r  3D checks: {:.0} s      ", t.elapsed().as_secs_f64());
    }
    let text = validate::report(&c);
    print!("{text}");
    if let Some(out) = rest.iter().find(|a| !a.starts_with("--")) {
        std::fs::write(out, &text)?;
        println!("Wrote {out}");
    }
    if c.iter().all(|c| c.pass()) {
        Ok(())
    } else {
        Err("some checks failed".into())
    }
}

fn path_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::pathloss::{self, Options, TuneGoal};
    use trace_core::touchstone;
    let b = board(file)?;
    let mut opt = Options::default();
    let mut goal: Option<TuneGoal> = None;
    let mut eye: Option<trace_core::eye::EyeSetup> = None;
    let mut eye_svg: Option<&str> = None;
    let mut eq_auto: Option<(bool, bool)> = None;
    let mut xtalk = false;
    let (mut ghz_set, mut points_set) = (false, false);
    let mut pins: Vec<&str> = Vec::new();
    let mut outs: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let next = |i: usize| -> Result<&str, String> {
            rest.get(i + 1)
                .copied()
                .ok_or_else(|| format!("{} needs a value", rest[i]))
        };
        match rest[i] {
            "--ghz" => {
                opt.ghz = next(i)?.trim_end_matches("GHz").parse()?;
                ghz_set = true;
                i += 1;
            }
            "--points" => {
                opt.points = next(i)?.parse()?;
                points_set = true;
                i += 1;
            }
            "--eye" => {
                let mut e = eye.take().unwrap_or_default();
                e.gbps = next(i)?
                    .to_ascii_lowercase()
                    .trim_end_matches("gbps")
                    .trim_end_matches("gb/s")
                    .trim_end_matches('g')
                    .parse()?;
                eye = Some(e);
                i += 1;
            }
            "--amp" | "--rise" | "--prbs" | "--bits" => {
                let mut e = eye.take().unwrap_or_default();
                let v = next(i)?;
                match rest[i] {
                    "--amp" => e.amplitude = v.trim_end_matches(['V', 'v']).parse()?,
                    "--rise" => e.rise_ps = v.trim_end_matches("ps").parse()?,
                    "--prbs" => e.prbs = v.trim_start_matches("PRBS").parse()?,
                    _ => e.bits = v.parse()?,
                }
                eye = Some(e);
                i += 1;
            }
            "--ffe" => {
                let mut e = eye.take().unwrap_or_default();
                let v = next(i)?;
                let (a, b) = v
                    .split_once(',')
                    .ok_or_else(|| format!("{v}: give PRE,POST (such as -0.05,-0.15)"))?;
                e.eq.pre = -a.trim().parse::<f64>()?.abs();
                e.eq.post = -b.trim().parse::<f64>()?.abs();
                eye = Some(e);
                i += 1;
            }
            "--ctle" => {
                let mut e = eye.take().unwrap_or_default();
                let v = next(i)?.to_ascii_lowercase();
                let (db, at) = v.split_once('@').unwrap_or((v.as_str(), ""));
                e.eq.ctle_db = db.trim_end_matches("db").parse()?;
                if !at.is_empty() {
                    e.eq.ctle_ghz = at.trim_end_matches("ghz").parse()?;
                }
                eye = Some(e);
                i += 1;
            }
            "--dfe" => {
                let mut e = eye.take().unwrap_or_default();
                let v = next(i)?;
                let (n, lim) = v.split_once('@').unwrap_or((v, ""));
                e.eq.dfe = n.trim().parse()?;
                if !lim.is_empty() {
                    e.eq.dfe_limit = lim.trim().parse()?;
                }
                eye = Some(e);
                i += 1;
            }
            "--ami" => {
                // An .ami parameter file, or an .ibs whose [Algorithmic
                // Model] names them (next to it).
                let mut e = eye.take().unwrap_or_default();
                let path = std::path::PathBuf::from(next(i)?);
                let text = std::fs::read_to_string(&path)
                    .map_err(|err| format!("{}: {err}", path.display()))?;
                let files: Vec<std::path::PathBuf> = if path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("ibs"))
                {
                    let dir = path.parent().unwrap_or(std::path::Path::new("."));
                    trace_core::ami::ami_files(&text)
                        .iter()
                        .map(|f| dir.join(f))
                        .collect()
                } else {
                    vec![path.clone()]
                };
                if files.is_empty() {
                    return Err(format!(
                        "{}: no [Algorithmic Model] .ami file named",
                        path.display()
                    )
                    .into());
                }
                for f in files {
                    let t = std::fs::read_to_string(&f)
                        .map_err(|err| format!("{}: {err}", f.display()))?;
                    let m = trace_core::ami::AmiModel::read(&t)
                        .map_err(|err| format!("{}: {err}", f.display()))?;
                    let (eq, notes) = m.equaliser(e.eq);
                    e.eq = eq;
                    println!(
                        "AMI {} ({}): the executable is not run; its parameters:",
                        m.name,
                        f.display()
                    );
                    for n in notes {
                        println!("  {n}");
                    }
                }
                eye = Some(e);
                i += 1;
            }
            "--eq" => {
                eq_auto = Some(match next(i)? {
                    "ffe" => (true, false),
                    "ctle" => (false, true),
                    _ => (true, true),
                });
                if eye.is_none() {
                    eye = Some(Default::default());
                }
                i += 1;
            }
            "--xtalk" => {
                xtalk = true;
                if eye.is_none() {
                    eye = Some(Default::default());
                }
            }
            "--eye-svg" => {
                eye_svg = Some(next(i)?);
                i += 1;
            }
            "--quick-vias" | "--no-vias" => opt.vias_3d = false,
            "--df" => {
                opt.tan_d = next(i)?.parse()?;
                i += 1;
            }
            "--fmin" => {
                opt.fmin = next(i)?.trim_end_matches("GHz").parse()?;
                i += 1;
            }
            "--tune" => {
                let mut g = goal.take().unwrap_or_default();
                // An optional band, "1-6" (GHz).
                if let Some((a, z)) = rest
                    .get(i + 1)
                    .and_then(|v| v.trim_end_matches("GHz").split_once('-'))
                {
                    if let (Ok(a), Ok(z)) = (a.parse::<f64>(), z.parse::<f64>()) {
                        g.band = (a, z);
                        i += 1;
                    }
                }
                goal = Some(g);
            }
            "--il-weight" => {
                let mut g = goal.take().unwrap_or_default();
                g.il_weight = next(i)?.parse()?;
                goal = Some(g);
                i += 1;
            }
            "--any" => opt.any_part = true,
            "--free" => {
                opt.free.push(next(i)?.to_string());
                i += 1;
            }
            "--fit" => {
                opt.fit.push(next(i)?.to_string());
                i += 1;
            }
            "--model" => {
                let a = next(i)?;
                let (pat, f) = a
                    .split_once('=')
                    .ok_or_else(|| format!("{a}: give PATTERN=file.sNp"))?;
                let n = touchstone::read(std::path::Path::new(f))?;
                println!(
                    "Model {pat}: {f} ({} port(s), {:.3}-{:.3} GHz, {} points)",
                    n.ports,
                    n.f.first().unwrap_or(&0.0),
                    n.f.last().unwrap_or(&0.0),
                    n.f.len()
                );
                opt.models.push((pat.to_string(), n));
                i += 1;
            }
            "--load" => {
                let f = next(i)?;
                opt.load = Some(touchstone::read(std::path::Path::new(f))?);
                i += 1;
            }
            a if a.starts_with("--") => return Err(format!("unknown option {a}").into()),
            a if a.contains('.')
                && [".s2p", ".svg", ".csv", ".txt"]
                    .iter()
                    .any(|e| a.to_ascii_lowercase().ends_with(e)) =>
            {
                outs.push(a)
            }
            a => pins.push(a),
        }
        i += 1;
    }
    let Some(from) = pins.first() else {
        return Err("give the start pin (J503.1, a part, or a net)".into());
    };
    opt.from = from.to_string();
    opt.to = pins.get(1).map(|s| s.to_string());
    if let Some(e) = &eye {
        // The edge's content reaches about 2.5 × the bit rate; a fine
        // step keeps the pulse from wrapping.
        if !ghz_set {
            opt.ghz = (2.5 * e.gbps).ceil().max(opt.ghz);
        }
        if !points_set {
            opt.points = ((opt.ghz * 40.0).ceil() as usize).max(opt.points);
        }
    }
    let t = std::time::Instant::now();
    let last = std::cell::Cell::new(String::new());
    let prog = |p: f64, what: &str| {
        if what != last.take().as_str() {
            eprintln!("  {:3.0} % {what}", p * 100.0);
        }
        last.set(what.to_string());
    };
    let rep = match &goal {
        None => pathloss::run(&b, &b.stackup, &opt, &prog)?,
        Some(g) => {
            let tuned = pathloss::tune(&b, &b.stackup, &opt, g, &prog)?;
            println!("Before: {}", tuned.before.summary());
            println!(
                "Tuned for {}-{} GHz{} ({} tries):",
                tuned.band.0,
                tuned.band.1,
                if opt.load.is_some() {
                    ", into the load"
                } else {
                    ""
                },
                tuned.evaluations
            );
            for c in &tuned.choices {
                println!(
                    "  {:<16} {:<10} {}",
                    c.site,
                    c.part,
                    if c.series {
                        "in series"
                    } else if c.across {
                        "across the pair"
                    } else {
                        "to ground"
                    }
                );
            }
            println!(
                "Worst return loss in the band: {:.1} -> {:.1} dB; mean insertion loss {:.3} -> {:.3} dB",
                tuned.worst.0, tuned.worst.1, tuned.il.0, tuned.il.1
            );
            tuned.after
        }
    };
    println!("{} ({:.0} s)", rep.summary(), t.elapsed().as_secs_f64());
    let top = rep.f.last().copied().unwrap_or(0.0);
    println!(
        "Ports: {} ({} ohm) to {} ({} ohm)",
        rep.start, rep.z_ref[0], rep.end, rep.z_ref[1]
    );
    println!(
        "  {:<44} {:>6} {:>8} {:>9} {:>9}  model",
        "section",
        "Z",
        "mil",
        format!("own@{top}"),
        "total dB"
    );
    for s in &rep.sections {
        println!(
            "  {:<44} {:>6} {:>8.0} {:>9.3} {:>9.3}  {}{}",
            format!("{} [{}]", s.what, s.net),
            s.z.map_or("".to_string(), |z| format!("{z:.1}")),
            s.length,
            s.loss_db,
            s.total_db,
            if s.diff { "(diff) " } else { "" },
            s.model
        );
    }
    let mut marks: Vec<f64> = [
        0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 15.0, 20.0, 30.0, 40.0,
    ]
    .into_iter()
    .filter(|f| *f < top - 1e-9)
    .collect();
    marks.push(top);
    let il: Vec<String> = marks
        .iter()
        .filter_map(|&f| rep.il_at(f).map(|d| format!("{f} GHz {d:.3}")))
        .collect();
    println!("Insertion loss, dB: {}", il.join(", "));
    if let Some((rl, f)) = rep.worst_rl() {
        println!("Return loss: worst {rl:.1} dB at {f:.2} GHz");
    }
    if !rep.s11_loaded.is_empty() {
        let w = rep.worst_loaded();
        if let Some((d, f)) = w {
            println!("Into the path with the load at the end: worst {d:.1} dB at {f:.2} GHz");
            let at: Vec<String> = [1.0, 3.0, 6.0]
                .into_iter()
                .filter_map(|g| {
                    let k = rep.f.iter().position(|x| *x >= g - 1e-9)?;
                    Some(format!("{g} GHz {:.1}", rep.s11_loaded[k].db()))
                })
                .collect();
            println!("  with the load, dB: {}", at.join(", "));
        }
    }
    for n in &rep.notes {
        println!("Note: {n}");
    }
    if let Some(e) = &mut eye {
        if xtalk {
            e.aggressors = trace_core::eye::aggressors(&b, &rep, e.amplitude);
            println!(
                "Crosstalk: {} net(s) run beside the path",
                e.aggressors.len()
            );
        }
        if let Some((ffe, ctle)) = eq_auto {
            let plain = trace_core::eye::EyeSetup {
                eq: Default::default(),
                ..e.clone()
            };
            let r0 = trace_core::eye::eye(&rep, &plain)?;
            print!("Without equalisation: {}", r0.summary());
            let c = trace_core::eye::optimise(&rep, e, ffe, ctle)?;
            println!(
                "Equalisation picked ({} tries): {}; worst case height {:.1} -> {:.1} mV",
                c.tries,
                c.eq.describe(e.gbps),
                c.before * 1e3,
                c.after * 1e3
            );
            e.eq = c.eq;
        }
        let r = trace_core::eye::eye(&rep, e)?;
        print!("{}", r.summary());
        if let Some(o) = eye_svg {
            std::fs::write(
                o,
                r.svg(&format!(
                    "{} to {} at {} Gbit/s",
                    rep.start, rep.end, e.gbps
                )),
            )?;
            println!("Wrote {o}");
        }
    }
    for o in outs {
        let lo = o.to_ascii_lowercase();
        let text = if lo.ends_with(".svg") {
            rep.svg(&format!("{} to {}", rep.start, rep.end))
        } else if lo.ends_with(".csv") {
            rep.csv()
        } else {
            rep.touchstone()
        };
        std::fs::write(o, text)?;
        println!("Wrote {o}");
    }
    Ok(())
}

fn lc_cmd(value: &str, rest: &[&str]) -> Res {
    use trace_core::lcparts::{self, ChipModel, Kind};
    use trace_core::pdn::{self, Package};
    if value == "--list" {
        for f in lcparts::FAMILIES {
            let what = match f.kind {
                Kind::Cap => format!("ESL {:.2} nH", f.esl * 1e9),
                Kind::Ind => {
                    let m = ChipModel {
                        family: f,
                        value: 10e-9,
                        class2: false,
                    };
                    format!("10 nH: SRF {:.2} GHz, Q {:.0} at 1 GHz", m.srf(), m.q(1.0))
                }
            };
            println!(
                "{:<40} {} {:<11} {:<18} {}",
                f.name,
                f.case.label(),
                f.tech,
                if f.keys.is_empty() {
                    "(by case)".to_string()
                } else {
                    f.keys.join(",")
                },
                what
            );
        }
        return Ok(());
    }
    let mut case = Package::P0402;
    let mut family: Option<String> = None;
    let (mut lo, mut hi, mut points) = (0.1f64, 6.0f64, 13usize);
    let mut i = 0;
    while i < rest.len() {
        let v = rest.get(i + 1).copied();
        let need = || v.ok_or_else(|| format!("{} needs a value", rest[i]));
        match rest[i] {
            "--case" => {
                case = match need()? {
                    "0201" => Package::P0201,
                    "0402" => Package::P0402,
                    "0603" => Package::P0603,
                    "0805" => Package::P0805,
                    "1206" => Package::P1206,
                    c => {
                        return Err(
                            format!("--case {c}: give 0201, 0402, 0603, 0805 or 1206").into()
                        )
                    }
                };
                i += 1;
            }
            "--family" | "--part" => {
                family = Some(need()?.to_string());
                i += 1;
            }
            "--band" => {
                let b = need()?.trim_end_matches("GHz");
                let (a, z) = b
                    .split_once('-')
                    .ok_or_else(|| format!("{b}: give LOW-HIGH in GHz, such as 0.1-6"))?;
                lo = a.parse()?;
                hi = z.parse()?;
                i += 1;
            }
            "--points" => {
                points = need()?.parse::<usize>()?.max(2);
                i += 1;
            }
            o => return Err(format!("trace lc: unknown option {o}").into()),
        }
        i += 1;
    }
    if !(lo > 0.0 && hi > lo) {
        return Err("--band: give LOW-HIGH with LOW above 0".into());
    }
    let text = family.clone().unwrap_or_default();
    let m = if let Some(h) = trace_core::pathloss::parse_henries(value)
        .filter(|_| value.to_ascii_lowercase().contains('h'))
    {
        let mut m = ChipModel::inductor(h, case, &text);
        if let Some(f) = family
            .as_deref()
            .and_then(|f| lcparts::family_named(Kind::Ind, f))
        {
            m.family = f;
        }
        m
    } else if let Some(c) = pdn::parse_farads(value) {
        let mut m = ChipModel::capacitor(c, case, &format!("{text} {value}"));
        if let Some(f) = family
            .as_deref()
            .and_then(|f| lcparts::family_named(Kind::Cap, f))
        {
            m.family = f;
        }
        m
    } else {
        return Err(format!("{value}: give a value such as 10nH, 4n7H, 1.2pF or 100nF").into());
    };
    if let Some(f) = &family {
        let kind = m.kind();
        if lcparts::family_named(kind, f).is_none() {
            eprintln!("note: no family matches {f}; using {}", m.family.name);
        }
    }
    // Log-spaced points over the band.
    let r = (hi / lo).powf(1.0 / (points - 1) as f64);
    let freqs: Vec<f64> = (0..points).map(|k| lo * r.powi(k as i32)).collect();
    print!("{}", m.table(&freqs));
    Ok(())
}

fn rf_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::rfreport::{self, Setup};
    use trace_core::touchstone;
    let b = board(file)?;
    let mut setup = Setup::default();
    let mut outs: Vec<&str> = Vec::new();
    let mut dir: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        let next = |i: usize| -> Result<&str, String> {
            rest.get(i + 1)
                .copied()
                .ok_or_else(|| format!("{} needs a value", rest[i]))
        };
        match rest[i] {
            "--band" => {
                let v = next(i)?.trim_end_matches("GHz");
                let (a, z) = v
                    .split_once('-')
                    .ok_or_else(|| format!("{v}: give LOW-HIGH in GHz, such as 0.5-6"))?;
                setup.band = (a.parse()?, z.parse()?);
                if setup.band.1 <= setup.band.0 {
                    return Err("--band: the top must be above the bottom".into());
                }
                i += 1;
            }
            "--ghz" => {
                setup.band.1 = next(i)?.trim_end_matches("GHz").parse()?;
                i += 1;
            }
            "--fmin" => {
                setup.band.0 = next(i)?.trim_end_matches("GHz").parse()?;
                i += 1;
            }
            "--points" => {
                setup.points = next(i)?.parse()?;
                i += 1;
            }
            "--quick-vias" | "--no-vias" => setup.vias_3d = false,
            "--df" => {
                setup.tan_d = next(i)?.parse()?;
                i += 1;
            }
            "--rl" => {
                setup.rl_goal = next(i)?.trim_end_matches("dB").parse::<f64>()?.abs();
                i += 1;
            }
            "--il-budget" => {
                setup.il_budget = Some(next(i)?.trim_end_matches("dB").parse::<f64>()?.abs());
                i += 1;
            }
            "--only" => {
                setup
                    .only
                    .extend(next(i)?.split(',').map(|s| s.trim().to_string()));
                i += 1;
            }
            "--from" => {
                setup.extra.push(next(i)?.to_string());
                i += 1;
            }
            "--fit" => {
                setup.fit.push(next(i)?.to_string());
                i += 1;
            }
            "--model" | "--load" => {
                let a = next(i)?;
                let (pat, f) = a
                    .split_once('=')
                    .ok_or_else(|| format!("{a}: give PATTERN=file.sNp"))?;
                let n = touchstone::read(std::path::Path::new(f))?;
                let name = std::path::Path::new(f)
                    .file_name()
                    .map_or(f.to_string(), |x| x.to_string_lossy().to_string());
                println!(
                    "{} {pat}: {name} ({} port(s), {:.3}-{:.3} GHz)",
                    if rest[i] == "--load" { "Load" } else { "Model" },
                    n.ports,
                    n.f.first().unwrap_or(&0.0),
                    n.f.last().unwrap_or(&0.0)
                );
                if rest[i] == "--load" {
                    setup.loads.push((pat.to_string(), name, n));
                } else {
                    setup.models.push((pat.to_string(), n));
                }
                i += 1;
            }
            "--out" => {
                dir = Some(next(i)?);
                i += 1;
            }
            a if a.starts_with("--") => return Err(format!("unknown option {a}").into()),
            a => outs.push(a),
        }
        i += 1;
    }
    let t = std::time::Instant::now();
    let last = std::cell::Cell::new(String::new());
    let prog = |p: f64, what: &str| {
        if what != last.take().as_str() {
            eprintln!("  {:3.0} % {what}", p * 100.0);
        }
        last.set(what.to_string());
    };
    let rep = rfreport::run(&b, &b.stackup, &setup, &prog)?;
    let text = rep.text();
    print!("{text}");
    println!("({:.0} s)", t.elapsed().as_secs_f64());
    let title = format!(
        "RF paths of {}",
        std::path::Path::new(file)
            .file_name()
            .map_or(file.to_string(), |n| n.to_string_lossy().to_string())
    );
    let write = |o: &str, body: String| -> Res {
        std::fs::write(o, body)?;
        println!("Wrote {o}");
        Ok(())
    };
    for o in &outs {
        let lo = o.to_ascii_lowercase();
        if lo.ends_with(".svg") {
            write(o, rep.svg(&title))?;
        } else if lo.ends_with(".csv") {
            write(o, rep.csv())?;
        } else {
            write(o, text.clone())?;
        }
    }
    if let Some(d) = dir {
        let d = std::path::Path::new(d);
        std::fs::create_dir_all(d)?;
        let at = |n: &str| d.join(n).to_string_lossy().to_string();
        write(&at("rf-report.txt"), text.clone())?;
        write(&at("rf-report.csv"), rep.csv())?;
        write(&at("rf-report.svg"), rep.svg(&title))?;
        for p in &rep.paths {
            if let Ok(r) = &p.report {
                let stem = p.file_stem();
                std::fs::write(d.join(format!("{stem}.s2p")), r.touchstone())?;
                std::fs::write(
                    d.join(format!("{stem}.svg")),
                    r.svg(&format!(
                        "{} {}: {} to {}",
                        p.class.name(),
                        p.name,
                        r.start,
                        r.end
                    )),
                )?;
            }
        }
        println!("Wrote each path's .s2p and .svg to {}", d.display());
    }
    if rep.failing() > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn thermal_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::thermal::{self, Air, Heatsink, Setup};
    use trace_core::thermfield;
    let b = board(file)?;
    let mut setup = Setup::new();
    let mut sinks: Vec<(String, Heatsink)> = Vec::new();
    let mut outs: Vec<&str> = Vec::new();
    let mut check = false;
    let mut speed = 0.0;
    let mut vertical = false;
    let mut maps_q: Vec<thermfield::TQuantity> = thermfield::TQuantity::ALL.to_vec();
    let mut all_planes = false;
    let mut at: Option<[f64; 2]> = None;
    let mut decades = 3.0;
    let mut sweep = thermfield::Sweep::Depth;
    let mut irs: Vec<&str> = Vec::new();
    let mut couple = true;
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let mut val = || it.next().copied().ok_or(format!("{a} needs a value"));
        match a {
            "--ir" => irs.push(val()?),
            "--no-couple" => couple = false,
            "--power" => {
                for p in val()?.split(',') {
                    setup.sources.push(thermal::parse_power(&b, p)?);
                }
            }
            "--heatsink" => {
                let v = val()?;
                let (part, spec) = v.split_once('=').ok_or("--heatsink: PART=LxWxH[,...]")?;
                sinks.push((part.trim().to_string(), Heatsink::parse(spec)?));
            }
            "--ambient" => {
                setup.ambient_c = val()?
                    .trim_end_matches(['C', 'c'])
                    .parse()
                    .map_err(|_| "--ambient: not °C")?
            }
            "--air" => {
                speed = val()?
                    .trim_end_matches("m/s")
                    .parse()
                    .map_err(|_| "--air: not m/s")?
            }
            "--vertical" => vertical = true,
            "--cell" => {
                setup.cell_mm = val()?
                    .trim_end_matches("mm")
                    .parse()
                    .map_err(|_| "--cell: not mm")?
            }
            "--k-diel" => {
                let v = val()?;
                let (i, z) = v.split_once('/').unwrap_or((v, v));
                setup.k_diel = Some((
                    i.parse().map_err(|_| "--k-diel: not W/mK")?,
                    z.parse().map_err(|_| "--k-diel: not W/mK")?,
                ));
            }
            "--emissivity" => {
                setup.emissivity = val()?.parse().map_err(|_| "--emissivity: not a number")?
            }
            "--check" => check = true,
            "--maps" => {
                maps_q = val()?
                    .split(',')
                    .map(|q| {
                        thermfield::TQuantity::parse(q)
                            .ok_or(format!("--maps: {q}? (t, flux, gradient, power, air)"))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
            "--planes" => all_planes = val()?.eq_ignore_ascii_case("all"),
            "--at" => {
                let v = val()?;
                let (x, y) = v.split_once(',').ok_or("--at: X,Y in mm")?;
                at = Some([
                    x.trim()
                        .trim_end_matches("mm")
                        .parse()
                        .map_err(|_| "--at: not mm")?,
                    y.trim()
                        .trim_end_matches("mm")
                        .parse()
                        .map_err(|_| "--at: not mm")?,
                ]);
            }
            "--decades" => decades = val()?.parse().map_err(|_| "--decades: not a number")?,
            "--sweep" => {
                let v = val()?;
                sweep = thermfield::Sweep::parse(v).ok_or(format!("--sweep: {v}? (depth, x, y)"))?
            }
            _ if !a.starts_with("--") => outs.push(a),
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    setup.air = if speed > 0.0 {
        Air::Forced { speed }
    } else {
        Air::Natural { vertical }
    };
    for (part, h) in sinks {
        let s = setup
            .sources
            .iter_mut()
            .find(|s| b.components[s.part].designator.eq_ignore_ascii_case(&part))
            .ok_or(format!("--heatsink {part}: give its --power first"))?;
        s.heatsink = Some(h);
    }
    for s in &setup.sources {
        println!(
            "{}: {:.2} W, θJC {:.2} K/W, θJB {:.2} K/W{}",
            b.components[s.part].designator,
            s.watts,
            s.theta_jc,
            s.theta_jb,
            s.heatsink
                .as_ref()
                .map_or(String::new(), |h| format!("; heatsink {}", h.describe()))
        );
    }
    println!(
        "Air: {}, ambient {:.1} °C",
        match setup.air {
            Air::Forced { speed } => format!("{speed:.1} m/s along x"),
            Air::Natural { vertical: true } => "still, board on its edge".into(),
            Air::Natural { vertical: false } => "still, board lying flat".into(),
        },
        setup.ambient_c
    );
    let rails = irs
        .iter()
        .map(|spec| ir_rail(&b, spec))
        .collect::<Result<Vec<_>, _>>()?;
    let t = std::time::Instant::now();
    let r = if !rails.is_empty() {
        if check {
            println!("(--check is skipped with --ir)");
        }
        let mut es = trace_core::etherm::Setup::new(rails, setup.clone());
        es.couple = couple;
        let er = trace_core::etherm::solve(&b, &es)?;
        eprintln!(
            "  {} solve in {:.1} s",
            if couple { "coupled" } else { "one-pass" },
            t.elapsed().as_secs_f64()
        );
        let text = er.report(&b);
        print!("{text}");
        for o in outs
            .iter()
            .filter(|o| o.to_ascii_lowercase().ends_with(".txt"))
        {
            std::fs::write(o, &text)?;
            println!("Wrote {o}");
        }
        outs.retain(|o| !o.to_ascii_lowercase().ends_with(".txt"));
        er.thermal
    } else if check {
        let mc = thermal::check_mesh(&b, &setup)?;
        println!(
            "Grid check (cells {:.2} and {:.2} mm):",
            mc.coarse.cell, mc.fine.cell
        );
        for (d, tj, e) in &mc.error {
            println!("  {d}: Tj {tj:.1} °C ± {e:.2} K");
        }
        mc.fine
    } else {
        thermal::solve(&b, &setup)?
    };
    if irs.is_empty() {
        eprintln!("  solved in {:.1} s", t.elapsed().as_secs_f64());
        print!("{}", r.report());
    }
    let title = format!(
        "{}: temperatures",
        Path::new(file)
            .file_stem()
            .map_or(String::new(), |s| s.to_string_lossy().into_owned())
    );
    let cuts = r.field.planes(all_planes, at);
    for o in outs {
        let low = o.to_ascii_lowercase();
        if low.ends_with(".gif") {
            // One GIF per quantity asked; the first keeps the given name.
            for (k, &q) in maps_q.iter().enumerate() {
                let name = if k == 0 {
                    o.to_string()
                } else {
                    format!("{}-{}.gif", &o[..o.len() - 4], q.short())
                };
                std::fs::write(&name, r.field.gif(q, sweep, decades, 40))?;
                println!("Wrote {name} ({} swept {:?})", q.label(), sweep);
            }
            continue;
        }
        let text = if low.ends_with(".svg") {
            r.field.svg(&title, &maps_q, &cuts, decades)
        } else if low.ends_with(".csv") {
            r.csv()
        } else {
            r.report()
        };
        std::fs::write(o, text)?;
        println!("Wrote {o}");
    }
    Ok(())
}

/// A rail for `trace thermal --ir NET=AMPS[@SOURCE][:VOLTS]`: loads
/// shared by pad count, as `trace ir` does.
fn ir_rail(b: &Board, spec: &str) -> Result<trace_core::pi::Setup, Box<dyn std::error::Error>> {
    let (net, rest) = spec
        .split_once('=')
        .ok_or(format!("--ir wants NET=AMPS[@SOURCE][:VOLTS], not {spec}"))?;
    let (rest, volts) = match rest.split_once(':') {
        Some((r, v)) => (
            r,
            Some(
                v.trim_end_matches(['V', 'v'])
                    .parse::<f64>()
                    .map_err(|_| format!("not a voltage: {v}"))?,
            ),
        ),
        None => (rest, None),
    };
    let (total, source) = match rest.split_once('@') {
        Some((a, s)) => (a, Some(s)),
        None => (rest, None),
    };
    let total = amps(total).ok_or(format!("not a current: {total}"))?;
    let s = trace_core::etherm::rail(b, net, total, source, volts)?;
    let (id, volts, source) = (s.net, s.volts, s.source);
    println!(
        "{}: {:.3} V from {}, {:.3} A shared by {} loads",
        b.nets[id as usize].name,
        volts,
        b.components[source].designator,
        total,
        s.loads.len()
    );
    Ok(s)
}

fn bus_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::bussim::{self, BusSetup};
    let b = board(file)?;
    let mut setup = BusSetup::default();
    let mut outs: Vec<&str> = Vec::new();
    let mut rate_set = false;
    let num = |a: &str, v: &str, unit: &str| -> Result<f64, String> {
        v.trim()
            .to_ascii_lowercase()
            .trim_end_matches(unit)
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("{a}: {v} is not a number"))
    };
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let mut val = || it.next().copied().ok_or(format!("{a} needs a value"));
        match a {
            "--from" => setup.from = val()?.to_string(),
            "--to" => setup.to = Some(val()?.to_string()),
            "--strobe" | "--clock" => setup.strobe = Some(val()?.to_string()),
            "--rate" => {
                setup.mts = num(a, val()?, "mt/s")?;
                rate_set = true;
            }
            "--swing" => setup.swing = num(a, val()?, "v")?,
            "--rise" => setup.rise_ps = num(a, val()?, "ps")?,
            "--setup" => setup.setup_ps = num(a, val()?, "ps")?,
            "--hold" => setup.hold_ps = num(a, val()?, "ps")?,
            "--offset" => setup.strobe_offset_ui = num(a, val()?, "ui")?,
            "--edge-aligned" => setup.strobe_offset_ui = 0.0,
            "--prbs" => setup.prbs = num(a, val()?, "")? as u32,
            "--no-xtalk" => setup.xtalk = false,
            "--vias-3d" => setup.vias_3d = true,
            "--mask" => {
                let v = val()?;
                let (h, w) = v.split_once(',').ok_or("--mask: HEIGHTmV,WIDTHUI")?;
                let h = num(a, h, "mv")? / 1e3;
                let w = num(a, w, "ui")?;
                if !(0.0..1.0).contains(&w) || h <= 0.0 {
                    return Err("--mask: height above 0 mV, width below 1 UI".into());
                }
                setup.mask = Some((h, w));
            }
            _ if a.starts_with("--") => return Err(format!("bus: unknown option {a}").into()),
            _ => {
                let low = a.to_ascii_lowercase();
                if low.ends_with(".svg") || low.ends_with(".csv") || low.ends_with(".txt") {
                    outs.push(a);
                } else {
                    setup.nets.push(a.to_string());
                }
            }
        }
    }
    if !rate_set {
        return Err("bus: give --rate in MT/s (DDR3-1600: 1600)".into());
    }
    if setup.nets.is_empty() {
        return Err("bus: name the bus's nets (patterns such as \"DDR_D*\" work)".into());
    }
    let t0 = std::time::Instant::now();
    let prog = |f: f64, what: &str| eprint!("\r  {:>3.0}% {:<40}", f * 100.0, what);
    let r = bussim::run(&b, &setup, &prog)?;
    eprintln!();
    print!("{}", r.report());
    println!("({:.1} s)", t0.elapsed().as_secs_f64());
    let title = format!(
        "{} bus timing",
        Path::new(file)
            .file_stem()
            .map_or(String::new(), |s| s.to_string_lossy().into_owned())
    );
    for o in outs {
        let low = o.to_ascii_lowercase();
        let text = if low.ends_with(".svg") {
            r.svg(&title)
        } else if low.ends_with(".csv") {
            r.csv()
        } else {
            r.report()
        };
        std::fs::write(o, text)?;
        println!("Wrote {o}");
    }
    if !r.passes() {
        std::process::exit(1);
    }
    Ok(())
}

fn emi_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::emi::sim::{RailSpec, SignalSpec, SimSetup};
    use trace_core::emi::{self, EmiSetup, FastNet, Limit, Severity};
    let b = board(file)?;
    let mut setup = EmiSetup::default();
    let mut sim = SimSetup::default();
    let mut run_sim = true;
    let mut map_out: Option<String> = None;
    let mut outs: Vec<&str> = Vec::new();
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let mut val = || it.next().copied().ok_or(format!("{a} needs a value"));
        match a {
            "--net" => {
                let v = val()?;
                setup.nets.push(FastNet::parse(v)?);
                sim.signals.push(SignalSpec::parse(v)?);
            }
            "--signal" => sim.signals.push(SignalSpec::parse(val()?)?),
            "--rail" => sim.rails.push(RailSpec::parse(val()?)?),
            "--cable" => {
                let v = val()?;
                let (d, l) = v.split_once('=').ok_or("--cable J1=2m")?;
                let l = l.trim().trim_end_matches('m');
                sim.cables.push((
                    d.trim().to_string(),
                    l.parse().map_err(|_| format!("--cable: not metres: {l}"))?,
                ));
            }
            "--ibis" => {
                let v = val()?;
                let (d, f) = v.split_once('=').ok_or("--ibis U1=file.ibs")?;
                sim.ibis.push((
                    d.trim().to_string(),
                    trace_core::ibis::load(Path::new(f.trim()))?,
                ));
            }
            "--no-cmos" => sim.cmos = false,
            "--no-planes" => sim.planes = false,
            "--quick" => run_sim = false,
            "--map" => map_out = Some(val()?.to_string()),
            "--no-auto" => setup.auto = false,
            "--clock" => {
                let f = FastNet::parse(&format!("*={}", val()?))?;
                setup.auto_freq = f.freq;
                setup.auto_rise = f.rise;
                setup.auto_volts = f.volts;
            }
            "--limit" => {
                let v = val()?;
                setup.limit = Limit::parse(v)
                    .ok_or_else(|| format!("--limit: {v} (fcc-b, fcc-a, cispr-b, cispr-a)"))?;
                sim.limit = setup.limit;
            }
            "--margin" => {
                setup.margin_db = val()?
                    .trim_end_matches("dB")
                    .parse()
                    .map_err(|_| "--margin: not dB")?;
                sim.margin_db = setup.margin_db;
            }
            _ if a.starts_with("--") => return Err(format!("emi: unknown option {a}").into()),
            _ => outs.push(a),
        }
    }
    let t0 = std::time::Instant::now();
    let r = emi::check(&b, &setup);
    print!("{}", r.report());
    println!("({:.1} s)", t0.elapsed().as_secs_f64());
    let title = format!(
        "{} EMI",
        Path::new(file)
            .file_stem()
            .map_or(String::new(), |s| s.to_string_lossy().into_owned())
    );
    let sres = if run_sim {
        let t1 = std::time::Instant::now();
        let last = std::cell::Cell::new(-1i32);
        let progress = |f: f64| {
            let pc = (f * 100.0) as i32;
            if pc != last.get() {
                last.set(pc);
                eprint!("\r  simulating… {pc}%");
            }
        };
        let s = emi::sim::simulate(&b, &sim, &progress)?;
        eprintln!();
        println!();
        print!("{}", s.report());
        println!("({:.1} s)", t1.elapsed().as_secs_f64());
        Some(s)
    } else {
        None
    };
    for o in outs {
        let low = o.to_ascii_lowercase();
        let text = if low.ends_with(".svg") {
            match &sres {
                Some(s) => s.svg(&title),
                None => r.svg(&title),
            }
        } else if low.ends_with(".csv") {
            r.csv()
        } else {
            let mut t = r.report();
            if let Some(s) = &sres {
                t.push('\n');
                t.push_str(&s.report());
            }
            t
        };
        std::fs::write(o, text)?;
        println!("Wrote {o}");
    }
    if let (Some(m), Some(s)) = (&map_out, &sres) {
        match s.map_svg(&b, &title) {
            Some(text) => {
                std::fs::write(m, text)?;
                println!("Wrote {m}");
            }
            None => println!("No near-field map (board too large or empty)"),
        }
    }
    if r.count(Severity::High) > 0 || sres.as_ref().is_some_and(|s| s.worst.1 < 0.0) {
        std::process::exit(1);
    }
    Ok(())
}

fn flex_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::flex;
    let mut b = board(file)?;
    let mut lim = flex::Limits::default();
    let mut out: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        let next = |i: usize| -> Result<&str, String> {
            rest.get(i + 1)
                .copied()
                .ok_or_else(|| format!("{} needs a value", rest[i]))
        };
        match rest[i] {
            "--keepout" => {
                lim.edge_keepout = next(i)?.parse()?;
                i += 1;
            }
            "--angle" => {
                lim.cross_angle = next(i)?.parse()?;
                i += 1;
            }
            // Give every bend (or one: B1=radius) a radius, mil.
            "--radius" => {
                let v = next(i)?;
                let (name, r) = v.split_once('=').map_or((None, v), |(n, r)| (Some(n), r));
                let r: f64 = r.trim_end_matches("mil").parse()?;
                for bd in b.bends.iter_mut() {
                    if name.is_none_or(|n| n.eq_ignore_ascii_case(&bd.name)) {
                        bd.radius = trace_core::Length::from_mil(r);
                    }
                }
                i += 1;
            }
            "--dynamic" => b.bends.iter_mut().for_each(|bd| bd.dynamic = true),
            x if x.starts_with("--") => return Err(format!("unknown option {x}").into()),
            x => out = Some(x),
        }
        i += 1;
    }
    let issues = flex::check(&b, &lim);
    let text = flex::report(&b, &issues);
    print!("{text}");
    if let Some(o) = out {
        std::fs::write(o, &text)?;
        println!("Wrote {o}");
    }
    Ok(())
}

fn compare_cmd(a: &str, b: &str, rest: &[&str]) -> Res {
    use trace_core::compare::{compare, Options};
    let mut opt = Options::default();
    let mut out: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--tol" => {
                opt.move_tol = rest.get(i + 1).ok_or("--tol needs mil")?.parse()?;
                i += 1;
            }
            "--length-tol" => {
                opt.length_tol = rest.get(i + 1).ok_or("--length-tol needs mil")?.parse()?;
                i += 1;
            }
            "--no-routing" => opt.routing = false,
            x if x.starts_with("--") => return Err(format!("unknown option {x}").into()),
            x => out = Some(x),
        }
        i += 1;
    }
    let (ba, bb) = (board(a)?, board(b)?);
    let c = compare(&ba, &bb, &opt);
    let name = |p: &str| {
        std::path::Path::new(p)
            .file_name()
            .map_or(p.to_string(), |n| n.to_string_lossy().to_string())
    };
    let text = c.report(&name(a), &name(b));
    print!("{text}");
    if let Some(o) = out {
        let body = if o.to_ascii_lowercase().ends_with(".csv") {
            c.csv()
        } else {
            text
        };
        std::fs::write(o, body)?;
        println!("Wrote {o}");
    }
    if c.changes.is_empty() {
        Ok(())
    } else {
        std::process::exit(1)
    }
}

fn bom_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::bom;
    let mut boards = 1u64;
    let mut files: Vec<&str> = Vec::new();
    let mut key = std::env::var("MOUSER_API_KEY").ok();
    let (mut refresh, mut cache, mut template, mut out) = (false, true, None, None);
    let mut i = 0;
    while i < rest.len() {
        let next = |n: &str| rest.get(i + 1).copied().ok_or(format!("{n} needs a value"));
        match rest[i] {
            "--boards" => {
                boards = next("--boards")?.parse()?;
                i += 1;
            }
            "--parts" => {
                files.push(next("--parts")?);
                i += 1;
            }
            "--mouser" => {
                key = Some(next("--mouser")?.to_string());
                i += 1;
            }
            "--template" => {
                template = Some(next("--template")?);
                i += 1;
            }
            "--refresh" => refresh = true,
            "--no-cache" => cache = false,
            x if x.starts_with("--") => return Err(format!("unknown option {x}").into()),
            x => out = Some(x),
        }
        i += 1;
    }
    let b = board(file)?;
    let mut b0 = bom::build(&b);
    let mut db = if cache {
        bom::load_cache()
    } else {
        bom::Db::default()
    };
    for f in &files {
        let text = std::fs::read_to_string(f)?;
        let name = std::path::Path::new(f)
            .file_name()
            .map_or(f.to_string(), |n| n.to_string_lossy().to_string());
        let n = db.add(bom::parts_csv(&text, &name)?);
        eprintln!("{n} part numbers from {f}");
    }
    if let Some(k) = key.filter(|k| !k.trim().is_empty()) {
        let want = bom::to_look_up(&b0, &db, refresh);
        if !want.is_empty() {
            eprintln!("Looking up {} part numbers at Mouser...", want.len());
            let (got, notes) = bom::mouser_fetch(&k, &want, &bom::today(), |d, n| {
                eprintln!("  {d}/{n}");
            })?;
            for n in &notes {
                eprintln!("  {n}");
            }
            let mut fetched = bom::Db::default();
            fetched.add(got);
            if cache {
                let mut c = bom::load_cache();
                c.add(fetched.parts.values().cloned().collect());
                bom::save_cache(&c)?;
            }
            db.add(fetched.parts.into_values().collect());
        }
    }
    bom::check(&mut b0, &db, boards);
    let text = b0.report();
    print!("{text}");
    if let Some(t) = template {
        std::fs::write(t, b0.parts_template())?;
        println!("Wrote {t}");
    }
    if let Some(o) = out {
        let body = if o.to_ascii_lowercase().ends_with(".csv") {
            b0.csv()
        } else {
            text
        };
        std::fs::write(o, body)?;
        println!("Wrote {o}");
    }
    if b0
        .lines
        .iter()
        .any(|l| l.worst() == Some(bom::Level::Error))
    {
        std::process::exit(1)
    }
    Ok(())
}

fn zcheck_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::zcheck::{self, Goal, Rule};
    let b = board(file)?;
    let mut goal = Goal::default();
    let mut out: Option<&str> = None;
    let mut i = 0;
    let rule = |a: &str, diff: bool| -> Result<Rule, String> {
        let (p, z) = a
            .rsplit_once('=')
            .ok_or_else(|| format!("{a}: give PATTERN=OHMS"))?;
        let ohms: f64 = z
            .trim_end_matches(|c: char| c.is_alphabetic())
            .parse()
            .map_err(|_| format!("{a}: bad ohms"))?;
        Ok(Rule {
            pattern: p.to_string(),
            diff,
            ohms,
        })
    };
    while i < rest.len() {
        let next = |i: usize| -> Result<&str, String> {
            rest.get(i + 1)
                .copied()
                .ok_or_else(|| format!("{} needs a value", rest[i]))
        };
        match rest[i] {
            "--tol" => {
                goal.tolerance = next(i)?.trim_end_matches('%').parse::<f64>()? / 100.0;
                i += 1;
            }
            "--rule" => {
                goal.rules.push(rule(next(i)?, false)?);
                i += 1;
            }
            "--diff" => {
                goal.rules.push(rule(next(i)?, true)?);
                i += 1;
            }
            "--no-pairs" => goal.pairs = false,
            "--no-rf" => goal.rf = false,
            "--no-vias" => goal.vias = false,
            "--no-name-pairs" => goal.pairs_by_name = false,
            "--ghz" => {
                goal.ghz = next(i)?.trim_end_matches("GHz").parse()?;
                i += 1;
            }
            "--via-kinds" => {
                goal.via_kinds = next(i)?.parse()?;
                i += 1;
            }
            "--min-length" => {
                goal.min_length = next(i)?.trim_end_matches("mil").parse()?;
                i += 1;
            }
            a if !a.starts_with("--") && out.is_none() => out = Some(a),
            a => return Err(format!("unknown option {a}").into()),
        }
        i += 1;
    }
    let geo = b.layer_geometry();
    let (named, _) = zcheck::with_name_pairs(&b, &goal);
    let nets = zcheck::controlled(named.as_ref().unwrap_or(&b), &goal);
    println!("Controlled nets: {}", nets.len());
    for c in nets.iter().take(40) {
        println!(
            "  {} {:.0} Ω {} ({})",
            c.name,
            c.ohms,
            if c.diff { "differential" } else { "single" },
            c.why
        );
    }
    if nets.len() > 40 {
        println!("  and {} more", nets.len() - 40);
    }
    let t = std::time::Instant::now();
    let last = std::cell::Cell::new(String::new());
    let rep = zcheck::check(&b, &b.stackup, &goal, &|p, what| {
        if what != last.take().as_str() {
            eprintln!("  {:3.0} % {what}", p * 100.0);
        }
        last.set(what.to_string());
    });
    println!("{} ({:.0} s)", rep.summary(), t.elapsed().as_secs_f64());
    let fails: Vec<_> = rep.failing().collect();
    if !fails.is_empty() {
        println!("Off target:");
        for f in &fails {
            println!("  {}", f.describe(&geo));
        }
    }
    let short: Vec<_> = rep
        .findings
        .iter()
        .filter(|f| f.short && f.off().abs() > rep.tolerance)
        .collect();
    if !short.is_empty() {
        println!(
            "Off but electrically short (under a twentieth of a wavelength at {} GHz):",
            goal.ghz
        );
        for f in &short {
            println!("  {}", f.describe(&geo));
        }
    }
    let ok: Vec<_> = rep
        .findings
        .iter()
        .filter(|f| f.off().abs() <= rep.tolerance)
        .collect();
    if !ok.is_empty() {
        println!("On target: {}", ok.len());
        for f in ok.iter().take(20) {
            println!("  {}", f.describe(&geo));
        }
    }
    if rep.vias.0 > 0 {
        println!(
            "Vias: {} kind(s), {} via(s) or pair(s){}",
            rep.vias.0,
            rep.vias.1,
            if goal.via_kinds == 0 {
                "; --via-kinds N solves the N worst in 3D too"
            } else {
                ""
            }
        );
    }
    for n in &rep.notes {
        println!("Note: {n}");
    }
    if let Some(o) = out {
        std::fs::write(o, rep.csv(&geo))?;
        println!("Wrote {o}");
    }
    Ok(())
}

/// `trace planar board LAYER x0,y0,x1,y1 [options] [out.sNp] [smith.svg]`:
/// the board's copper in that window (mil) on an outer layer, solved in
/// 3D with each two-pad part as a lumped port, then the parts' values
/// put in (or `--value R=V` in their place).
fn planar(file: &str, layer: &str, win: &str, rest: &[&str]) -> Res {
    use trace_core::{fem3d, planar, smith};
    let mut b = board(file)?;
    let geo = b.layer_geometry();
    // "all": a cut-out through every layer.
    let all = layer.eq_ignore_ascii_case("all");
    let l = if all {
        0
    } else {
        layer
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&n| n < geo.len())
            .or_else(|| geo.iter().position(|g| g.name.eq_ignore_ascii_case(layer)))
            .ok_or_else(|| format!("no copper layer {layer} (or \"all\" for a cut-out)"))?
            as u8
    };
    // "via:NET[,HALF]": a window HALF mil (default 120) about NET's first
    // via, and its pair partner's vias beside it.
    // The nets a via study drives (the rest are terminations).
    let mut focus: Vec<u32> = Vec::new();
    let w: Vec<f64> = if let Some(spec) = win.strip_prefix("via:") {
        let (net, half) = match spec.rsplit_once(',') {
            Some((n, h)) if h.parse::<f64>().is_ok() => (n, h.parse::<f64>().unwrap()),
            _ => (spec, 120.0),
        };
        let id = b
            .nets
            .iter()
            .position(|n| n.name.eq_ignore_ascii_case(net))
            .ok_or_else(|| format!("no net {net}"))? as u32;
        let first = b
            .geometry
            .vias
            .iter()
            .position(|v| v.net == Some(id))
            .ok_or_else(|| format!("net {net} has no via"))?;
        let (w, n, pair) = trace_core::cutout::around_via(&b, first, half).ok_or("no via")?;
        focus = trace_core::cutout::via_nets(&b, first);
        println!(
            "Window about {n} via(s) of {net}{} at ({:.1}, {:.1}) mil, +-{half} mil",
            if pair { " and its pair" } else { "" },
            (w[0] + w[2]) / 2.0,
            (w[1] + w[3]) / 2.0
        );
        w.to_vec()
    } else {
        win.split(',')
            .map(|x| x.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|_| "window: x0,y0,x1,y1 in mil, or via:NET[,HALF]")?
    };
    if w.len() != 4 {
        return Err("window: x0,y0,x1,y1 in mil, or via:NET[,HALF]".into());
    }
    let mut fmax = 6.0;
    let mut fmin = 0.0;
    let mut points = 100usize;
    let mut dof = 400_000usize;
    // A cut-out's copper needs many small elements more than high-order
    // ones: first order there.
    let mut order = if all { 1usize } else { 2 };
    let mut lossy = true;
    let mut values: Vec<(String, String)> = Vec::new();
    let mut outs: Vec<&str> = Vec::new();
    let mut hfss_out: Option<&str> = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match *a {
            "--fmax" => fmax = it.next().and_then(|x| x.parse().ok()).ok_or("--fmax GHz")?,
            "--fmin" => fmin = it.next().and_then(|x| x.parse().ok()).ok_or("--fmin GHz")?,
            "--points" => points = it.next().and_then(|x| x.parse().ok()).ok_or("--points N")?,
            "--fem-dof" => {
                dof = it
                    .next()
                    .and_then(|x| x.parse().ok())
                    .ok_or("--fem-dof N")?
            }
            "--order" => {
                order = it
                    .next()
                    .and_then(|x| x.parse().ok())
                    .ok_or("--order 1|2")?
            }
            "--lossless" => lossy = false,
            "--drive" => {
                let list = it.next().ok_or("--drive NET[,NET]...")?;
                focus.clear();
                for net in list.split(',') {
                    let id = b
                        .nets
                        .iter()
                        .position(|n| n.name.eq_ignore_ascii_case(net.trim()))
                        .ok_or_else(|| format!("no net {net}"))?;
                    focus.push(id as u32);
                }
            }
            "--all-ports" => focus.clear(),
            "--edge-plate" => {
                // An optional net name follows.
                let net = match it.clone().next() {
                    Some(n)
                        if !n.starts_with("--")
                            && b.nets.iter().any(|x| x.name.eq_ignore_ascii_case(n)) =>
                    {
                        it.next();
                        b.nets.iter().position(|x| x.name.eq_ignore_ascii_case(n))
                    }
                    _ => b
                        .nets
                        .iter()
                        .position(|x| x.name.to_ascii_uppercase().contains("GND")),
                };
                let o = &b.geometry.outline;
                if o.len() < 3 {
                    return Err("--edge-plate: the board has no outline".into());
                }
                let segs: Vec<_> = (0..o.len())
                    .map(|i| trace_core::EdgePlating {
                        from: o[i],
                        to: o[(i + 1) % o.len()],
                        net: net.map(|n| n as u32),
                        band: trace_core::EdgePlating::default_band(),
                    })
                    .collect();
                b.edge_plating.extend(segs);
            }
            "--coin" => {
                let s = it.next().ok_or("--coin X0,Y0,X1,Y1[,TOP:BOTTOM]")?;
                let v: Vec<&str> = s.split(',').collect();
                let n: Vec<f64> = v
                    .iter()
                    .take(4)
                    .map(|x| x.trim().parse())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "--coin X0,Y0,X1,Y1 (mil)")?;
                if n.len() != 4 {
                    return Err("--coin X0,Y0,X1,Y1 (mil)".into());
                }
                let last = b.stackup.copper_layers().count().saturating_sub(1) as u8;
                let (top, bottom) = match v.get(4) {
                    Some(l) => {
                        let (t, u) = l.split_once(':').ok_or("--coin ...,TOP:BOTTOM")?;
                        (
                            t.parse().map_err(|_| "--coin TOP")?,
                            u.parse().map_err(|_| "--coin BOTTOM")?,
                        )
                    }
                    None => (0, last),
                };
                let gnd = b
                    .nets
                    .iter()
                    .position(|x| x.name.to_ascii_uppercase().contains("GND"));
                b.coins.push(trace_core::Coin {
                    outline: vec![
                        trace_core::Point::mil(n[0], n[1]),
                        trace_core::Point::mil(n[2], n[1]),
                        trace_core::Point::mil(n[2], n[3]),
                        trace_core::Point::mil(n[0], n[3]),
                    ],
                    top,
                    bottom,
                    net: gnd.map(|g| g as u32),
                });
            }
            "--enclosure" => {
                let s = it.next().ok_or("--enclosure LID,FLOOR,GAP (mm)")?;
                let n: Vec<f64> = s
                    .split(',')
                    .map(|x| x.trim().parse())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "--enclosure LID,FLOOR,GAP (mm)")?;
                if n.len() != 3 || n.iter().any(|x| *x <= 0.0) {
                    return Err("--enclosure LID,FLOOR,GAP: three sizes in mm".into());
                }
                b.enclosure = Some(trace_core::Enclosure {
                    lid_mm: n[0],
                    floor_mm: n[1],
                    gap_mm: n[2],
                });
            }
            "--hfss" => hfss_out = Some(*it.next().ok_or("--hfss OUT.py")?),
            "--value" => {
                let x = it.next().ok_or("--value REF=VALUE")?;
                let (r, v) = x.split_once('=').ok_or("--value REF=VALUE")?;
                values.push((r.to_string(), v.to_string()));
            }
            o if !o.starts_with("--") => outs.push(o),
            o => return Err(format!("unknown option {o}").into()),
        }
    }
    let win4 = [w[0], w[1], w[2], w[3]];
    let (model, parts, notes) = if all {
        trace_core::cutout::model(&b, win4, lossy, 1.0, &focus)
    } else {
        planar::model(&b, win4, l, lossy, 1.0)
    }
    .map_err(|e| e.to_string())?;
    println!(
        "{} 3D FEM: {} wave ports, {} parts as lumped ports, {} copper shapes",
        if all { "Cut-out" } else { "Planar" },
        model.ports.len(),
        parts.len(),
        model.sheets.len()
    );
    for n in &notes {
        println!("Note: {n}");
    }
    if std::env::var_os("TRACE_CUTOUT_DEBUG").is_some() {
        eprintln!("box {:?} {:?}", model.lo, model.hi);
        for p in &model.ports {
            eprintln!("{p:?}");
            if let fem3d::Mode::Diff { plus, .. } | fem3d::Mode::Tem { signal: plus } = p.mode {
                for s in model.sheets.iter().filter(|s| s.net == plus) {
                    eprintln!("   sheet at {:.3e} {:?}", s.at, s.poly);
                }
            }
        }
    }
    let what = if all {
        "Board cut-out"
    } else {
        "Planar window"
    };
    if render_model(&model, None, &format!("{what} (3D FEM model)"))? {
        return Ok(());
    }
    let mut setup = fem3d::Setup {
        fields: render_ask(fmax),
        f_adapt: fmax,
        sweep: sweep_points(fmin, fmax, points),
        // Differential ports only: 100 ohm, as a pair is specified.
        z_ref: Some(
            if model
                .ports
                .iter()
                .filter(|p| !p.passive)
                .all(|p| matches!(p.mode, fem3d::Mode::Diff { .. }))
                && model.lumped[parts.len()..].iter().all(|l| l.r == 100.0)
            {
                100.0
            } else {
                50.0
            },
        ),
        max_unknowns: dof,
        order,
        ..fem3d::Setup::default()
    };
    // The parts' values in place while the passes converge.
    let r = setup.z_ref.unwrap_or(50.0);
    setup.loads = parts
        .iter()
        .filter_map(|p| {
            let v = values
                .iter()
                .find(|x| x.0.eq_ignore_ascii_case(&p.designator))
                .map_or(p.value.as_str(), |x| x.1.as_str());
            planar::parse_load(&p.designator, v).map(|ld| (p.port, ld.gamma(fmax, r)))
        })
        .collect();
    // --hfss OUT.py: the HFSS script of this model, not solved here.
    if let Some(path) = hfss_out {
        let e =
            trace_core::hfss::script(&model, &setup, &format!("{what} of {file}, window {win}"));
        std::fs::write(path, &e.script).map_err(|e| format!("{path}: {e}"))?;
        println!("wrote {path} (HFSS IronPython: Tools > Run Script in ANSYS Electronics Desktop)");
        for n in &e.notes {
            println!("Note: {n}");
        }
        return Ok(());
    }
    let t0 = std::time::Instant::now();
    let sol = fem3d::solve(&model, &setup, |m| {
        eprintln!("  {m}");
        true
    })?;
    if sol.fields.is_some() {
        render_model(&model, sol.fields.as_ref(), &format!("{what} (3D FEM)"))?;
    }
    println!(
        "  {} after {} passes, {} unknowns, {:.0} s",
        if sol.converged {
            "converged"
        } else {
            "not converged"
        },
        sol.passes.len(),
        sol.unknowns,
        t0.elapsed().as_secs_f64()
    );
    let loads: Vec<Option<planar::Load>> = parts
        .iter()
        .map(|p| {
            let v = values
                .iter()
                .find(|x| x.0.eq_ignore_ascii_case(&p.designator))
                .map_or(p.value.as_str(), |x| x.1.as_str());
            planar::parse_load(&p.designator, v)
        })
        .collect();
    for (p, ld) in parts.iter().zip(&loads) {
        println!(
            "  {}: {}",
            p.designator,
            ld.map_or(format!("value {:?} not read: left open", p.value), |x| x
                .text())
        );
    }
    let ext = planar::with_loads(&sol, &parts, &loads);
    // The ports left once the parts are put in: driven wave ports, then
    // pin ports.
    let kept: Vec<usize> = (0..sol.n())
        .filter(|k| !parts.iter().any(|p| p.port == *k))
        .collect();
    let np = kept.len();
    let db = |z: trace_core::fdtd::Cx| 20.0 * z.abs().max(1e-12).log10();
    if all || np > 2 {
        // Each port: its Z0, return loss and where most of it goes.
        let last = sol.f.len() - 1;
        let picks = [last / 2, last];
        println!(
            "  Port                              Z0 (ohm)   {}",
            picks
                .iter()
                .map(|&k| format!("@{:.2} GHz: Sii, best Sji (dB) to", sol.f[k]))
                .collect::<Vec<_>>()
                .join("   ")
        );
        for i in 0..np {
            let z0 = sol.info.last().map_or(0.0, |x| x[kept[i]].z0);
            let mut line = format!("  {:<34}{:7.1}", sol.ports[kept[i]], z0);
            for &k in &picks {
                let s = &ext[k];
                let best = (0..np)
                    .filter(|&j| j != i)
                    .max_by(|&a, &b| s[a * np + i].abs().total_cmp(&s[b * np + i].abs()));
                line += &format!("   {:7.2}", db(s[i * np + i]));
                if let Some(j) = best {
                    line += &format!(" {:7.2} P{}", db(s[j * np + i]), j + 1);
                }
            }
            println!("{line}");
        }
    }
    println!("  GHz     S11 (dB)  S21 (dB)");
    for (k, f) in sol.f.iter().enumerate() {
        if (k + 1) % 10 == 0 {
            let s = &ext[k];
            println!(
                "  {f:6.2}  {:8.2}  {}",
                db(s[0]),
                if np > 1 {
                    format!("{:8.2}", db(s[np]))
                } else {
                    "-".into()
                }
            );
        }
    }
    for o in &outs {
        if o.ends_with(".svg") {
            let c = smith::Curve {
                name: format!(
                    "{} S11 with the parts",
                    kept.first().map_or("", |&k| sol.ports[k].as_str())
                ),
                points: sol.f.iter().zip(&ext).map(|(&f, s)| (f, s[0])).collect(),
            };
            std::fs::write(o, smith::svg(&[c], &[fmax / 2.0, fmax], 50.0, file))?;
            println!("  Saved {o}");
        } else {
            // The full S, lumped ports included, for re-tuning later.
            std::fs::write(o, sol.touchstone())?;
            println!(
                "  Saved {o} ({} ports: the wave ports, then the parts)",
                sol.n()
            );
        }
    }
    Ok(())
}

fn via(file: &str, from: &str, to: &str, rest: &[&str]) -> Res {
    use trace_core::fdtd::{self, ViaSetup};
    // A stack-up file alone (no board): the via in that stack-up.
    let b = if file.ends_with(".txt") {
        let st = std::fs::read_to_string(file)
            .map_err(|e| e.to_string())
            .and_then(|t| trace_core::stackfile::parse(&t))
            .map_err(|e| format!("{file}: {e}"))?;
        Board {
            stackup: st,
            ..Board::default()
        }
    } else {
        board(file)?
    };
    let geo = b.layer_geometry();
    let layer = |l: &str| -> Result<u8, String> {
        l.parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&n| n < geo.len())
            .or_else(|| geo.iter().position(|g| g.name.eq_ignore_ascii_case(l)))
            .map(|n| n as u8)
            .ok_or_else(|| {
                format!(
                    "no copper layer {l}; layers: {}",
                    geo.iter()
                        .map(|g| g.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    };
    let mut v = ViaSetup::new(layer(from)?, layer(to)?);
    if let Some((d, p, a)) = fdtd::board_via(&b) {
        v.drill = d;
        v.pad = p;
        v.antipad = a;
    }
    let mut outs: Vec<&str> = Vec::new();
    let mut optimise: Option<f64> = None;
    let mut free_pitch = false;
    let (mut try_backdrill, mut keep_pad, mut check) = (false, false, false);
    let mut accurate: Option<fdtd::Tolerance> = None;
    let mut quick = false;
    let mut fab: Option<trace_core::viaopt::FabLimits> = None;
    let mut target: Option<f64> = None;
    let mut feed: Option<f64> = None;
    // Field maps: output, dB depth, plane, quantity (for an animation).
    let mut field_outs: Vec<String> = Vec::new();
    let mut field_db = 40.0;
    let mut field_plane: Option<String> = None;
    // openEMS: compare, export only, its folder, program, cell, or
    // read a finished run.
    let mut oems_check = false;
    let mut fem_check = false;
    let mut fem_dof: Option<usize> = None;
    let mut oems_export: Option<String> = None;
    let mut oems_dir: Option<String> = None;
    let mut oems_read: Option<String> = None;
    let mut oems_exe: Option<String> = None;
    let mut oems_cell = 0.0;
    let mut field_q = trace_core::emfield::Quantity::E;
    let mut it = rest.iter();
    let len = |x: Option<&&str>, what: &str| -> Result<f64, Box<dyn std::error::Error>> {
        let x = x.ok_or(format!("{what} needs a length"))?;
        Ok(Length::parse(x).ok_or(format!("not a length: {x}"))?.mil())
    };
    while let Some(&a) = it.next() {
        match a {
            "--drill" => v.drill = len(it.next(), a)?,
            "--pad" => v.pad = len(it.next(), a)?,
            "--antipad" => v.antipad = len(it.next(), a)?,
            "--width" => v.w_from = Some(len(it.next(), a)?),
            "--width2" => v.w_to = Some(len(it.next(), a)?),
            "--pair" => v.pair = Some(len(it.next(), a)?),
            "--cell" => v.cell = len(it.next(), a)?,
            "--backdrill" => v.backdrill = true,
            "--oval" => v.antipad_oval = true,
            "--free-pitch" => free_pitch = true,
            "--try-backdrill" => try_backdrill = true,
            "--keep-pad" => keep_pad = true,
            "--check" if it.clone().next() == Some(&"fem") => {
                it.next();
                fem_check = true;
            }
            "--fem-dof" => {
                let x = it.next().ok_or("--fem-dof needs a count")?;
                fem_dof = Some(
                    x.parse::<usize>()
                        .map_err(|_| format!("not a count: {x}"))?,
                );
            }
            "--check" if it.clone().next() == Some(&"openems") => {
                it.next();
                oems_check = true;
            }
            "--export-openems" => {
                oems_export = Some(
                    it.next()
                        .ok_or("--export-openems needs a folder")?
                        .to_string(),
                )
            }
            "--openems-dir" => {
                oems_dir = Some(it.next().ok_or("--openems-dir needs a folder")?.to_string())
            }
            "--openems-read" => {
                oems_read = Some(
                    it.next()
                        .ok_or("--openems-read needs a folder")?
                        .to_string(),
                );
                oems_check = true;
            }
            "--openems-exe" => {
                oems_exe = Some(it.next().ok_or("--openems-exe needs a path")?.to_string())
            }
            "--openems-cell" => oems_cell = len(it.next(), a)?,
            "--check" => check = true,
            "--quick" => quick = true,
            "--accurate" => {
                let mut t = fdtd::Tolerance::default();
                // An optional tolerance: --accurate 0.02 (|S21| dB).
                if let Some(x) = it.clone().next().and_then(|x| x.parse::<f64>().ok()) {
                    it.next();
                    t.s21_db = x;
                    t.s11_db = (x * 20.0).max(0.25);
                }
                accurate = Some(t);
            }
            "--lossless" => v.metal_loss = false,
            "--conformal" => v.conformal = true,
            "--staircase" => v.conformal = false,
            "--rough" => {
                let x = it.next().ok_or("--rough needs um")?;
                v.rough_um = x
                    .trim_end_matches("um")
                    .parse::<f64>()
                    .map_err(|_| format!("not a roughness: {x}"))?;
            }
            "--feed" => feed = Some(len(it.next(), a)?),
            "--er" | "--df" => {
                let x = it.next().ok_or(format!("{a} needs a value"))?;
                let v_: f64 = x.parse().map_err(|_| format!("not a number: {x}"))?;
                if a == "--er" {
                    v.er = Some(v_);
                } else {
                    v.df = Some(v_);
                }
            }
            "--target" => {
                let x = it.next().ok_or("--target needs ohms")?;
                target = Some(
                    x.trim_end_matches(['o', 'h', 'm', 'Ω', 'O', 'H', 'M'])
                        .trim()
                        .parse::<f64>()
                        .map_err(|_| format!("not an impedance: {x}"))?,
                );
            }
            "--fab" => {
                // drill=8-20,ring=4,antipad=20-80,gap=4 (mil)
                let x = it.next().ok_or("--fab needs limits")?;
                let mut f = fab.unwrap_or_default();
                for part in x.split(',') {
                    let (k, val) = part
                        .split_once('=')
                        .ok_or(format!("--fab: {part}: not key=value"))?;
                    let n = |t: &str| -> Result<f64, String> {
                        Length::parse(t.trim())
                            .map(|l| l.mil())
                            .or_else(|| t.trim().parse().ok())
                            .ok_or(format!("--fab: not a length: {t}"))
                    };
                    let range = |t: &str| -> Result<(f64, f64), String> {
                        match t.split_once('-') {
                            Some((a, b)) => Ok((n(a)?, n(b)?)),
                            None => n(t).map(|v| (v, v)),
                        }
                    };
                    match k.trim() {
                        "drill" => f.drill = range(val)?,
                        "ring" => f.ring = n(val)?,
                        "antipad" => f.antipad = range(val)?,
                        "gap" | "clearance" => f.clearance = n(val)?,
                        _ => return Err(format!("--fab: unknown {k}").into()),
                    }
                }
                fab = Some(f);
            }
            "--optimise" | "--optimize" => {
                let x = it.next().ok_or("--optimise needs GHz")?;
                optimise = Some(
                    x.trim_end_matches(['G', 'g', 'H', 'h', 'z'])
                        .parse::<f64>()
                        .map_err(|_| format!("not a frequency: {x}"))?,
                );
            }
            "--returns" => {
                let x = it.next().ok_or("--returns needs N or N@distance")?;
                let (n, d) = x.split_once('@').unwrap_or((x, ""));
                v.returns = n.parse().map_err(|_| format!("not a count: {n}"))?;
                if !d.is_empty() {
                    v.return_dist = Length::parse(d).ok_or(format!("not a length: {d}"))?.mil();
                }
            }
            "--fields" => {
                // --fields 6[,10]GHz out.svg|out.gif
                let x = it.next().ok_or("--fields needs GHz")?;
                for f in x.trim_end_matches(['G', 'g', 'H', 'h', 'z']).split(',') {
                    v.fields.push(
                        f.trim()
                            .parse()
                            .map_err(|_| format!("not a frequency: {f}"))?,
                    );
                }
                field_outs.push(
                    it.next()
                        .ok_or("--fields needs an output (.svg or .gif)")?
                        .to_string(),
                );
            }
            "--field-db" => {
                let x = it.next().ok_or("--field-db needs dB")?;
                field_db = x
                    .trim_end_matches("dB")
                    .parse()
                    .map_err(|_| format!("not a number: {x}"))?;
            }
            "--field-plane" => {
                field_plane = Some(
                    it.next()
                        .ok_or("--field-plane needs a name or number")?
                        .to_string(),
                )
            }
            "--field-quantity" => {
                let x = it
                    .next()
                    .ok_or("--field-quantity needs E, H, energy or current")?;
                field_q = trace_core::emfield::Quantity::parse(x)
                    .ok_or(format!("not a quantity: {x} (E, H, energy, current)"))?;
            }
            "--fmax" => {
                let x = it.next().ok_or("--fmax needs GHz")?;
                v.fmax_ghz = x
                    .trim_end_matches(['G', 'g', 'H', 'h', 'z'])
                    .parse()
                    .map_err(|_| format!("not a frequency: {x}"))?;
            }
            // A .gif is always a field animation, never the Touchstone.
            _ if !a.starts_with("--") && a.to_ascii_lowercase().ends_with(".gif") => {
                field_outs.push(a.to_string())
            }
            _ if !a.starts_with("--") => outs.push(a),
            _ => return Err(format!("unknown option {a}").into()),
        }
    }
    // Materials given stand for the stack-up's everywhere (traces too).
    let (b, geo) = if v.er.is_some() || v.df.is_some() {
        let mut b = b;
        b.stackup = fdtd::materials(&b.stackup, v.er, v.df);
        let geo = b.layer_geometry();
        (b, geo)
    } else {
        (b, geo)
    };
    let names = |l: u8| geo[l as usize].name.clone();
    if let Some((er, df)) = fdtd::materials_between(&b.stackup, v.from, v.to) {
        println!(
            "Dielectric between the layers: Er {er:.2}, Df {df:.4}{}; copper {}",
            if v.er.is_some() || v.df.is_some() {
                " (as given)"
            } else {
                " (stack-up)"
            },
            if v.metal_loss {
                format!("loss on, {:.1} um rough", v.rough_um)
            } else {
                "perfect (--lossless)".into()
            }
        );
    }
    println!(
        "Via {} to {}{}: drill {:.1} mil, pad {:.1}, antipad {:.1}, {} return via(s) at {:.1} mil{}",
        names(v.from),
        names(v.to),
        v.pair.map_or(String::new(), |p| format!(", pair at {p:.1} mil pitch")),
        v.drill,
        v.pad,
        v.antipad,
        v.returns,
        v.return_dist,
        if v.backdrill { ", backdrilled" } else { "" }
    );
    if let Some(zt) = target {
        use trace_core::viaopt;
        let goal = match &fab {
            Some(f) => viaopt::ViaGoal::within(&v, v.fmax_ghz, f),
            None => viaopt::ViaGoal::around(&v, v.fmax_ghz),
        };
        let mut goal = goal;
        goal.accurate = if quick {
            None
        } else {
            Some(accurate.unwrap_or_default())
        };
        let t = std::time::Instant::now();
        let sz = viaopt::size_to(&b.stackup, &v, zt, &goal, &|p, what| {
            eprint!("\r  sizing… {:3.0}% {what:<44}", p * 100.0);
        })?;
        eprintln!("\r  sized in {:.0} s{:60}", t.elapsed().as_secs_f64(), "");
        if !sz.accurate.is_empty() {
            println!("Quick-grid solves (they steer the search):");
        }
        for (s, z) in &sz.steps {
            println!(
                "  {:>8}  {}",
                z.map_or("?".into(), |z| format!("{z:.1} Ω")),
                viaopt::describe(s)
            );
        }
        for (k, (s, z, verdict)) in sz.accurate.iter().enumerate() {
            println!(
                "Accurate solve {}: {} at {}\n{verdict}",
                k + 1,
                z.map_or("?".into(), |z| format!("{z:.1} Ω")),
                viaopt::describe(s)
            );
        }
        println!(
            "{}: {} gives {:.1} Ω (target {zt:.0} Ω)",
            if sz.reached { "Sized" } else { "Closest" },
            viaopt::describe(&sz.setup),
            sz.result.z_via.unwrap_or(f64::NAN)
        );
        if let Some(n) = &sz.note {
            println!("  {n}");
        }
        if optimise.is_none() {
            let title = format!("Via {} to {} ({zt:.0} Ω)", names(v.from), names(v.to));
            for out in &outs {
                let text = if out.to_ascii_lowercase().ends_with(".svg") {
                    sz.result.svg(&title)
                } else {
                    sz.result.touchstone(&title)
                };
                std::fs::write(out, text)?;
                println!("Wrote {out}");
            }
            return Ok(());
        }
        v = sz.setup.clone();
    }
    if let Some(fg) = optimise {
        use trace_core::viaopt;
        let mut goal = match &fab {
            Some(f) => viaopt::ViaGoal::within(&v, fg, f),
            None => viaopt::ViaGoal::around(&v, fg),
        };
        goal.try_backdrill = try_backdrill;
        goal.accurate = if quick {
            None
        } else {
            Some(accurate.unwrap_or_default())
        };
        if keep_pad {
            goal.pad = (v.pad, v.pad);
        }
        if free_pitch {
            if let Some(p) = v.pair {
                let pad = v.pad.max(v.drill);
                goal.pitch = ((pad + goal.clearance).min(p), (2.5 * pad).max(p));
            }
        }
        let t = std::time::Instant::now();
        let o = viaopt::optimise(&b.stackup, &v, &goal, &|p, what| {
            eprint!("\r  optimising… {:3.0}% {what:<40}", p * 100.0);
        })?;
        eprintln!(
            "\r  optimised in {:.0} s{:50}",
            t.elapsed().as_secs_f64(),
            ""
        );
        println!("Setups tried (worst return loss to {fg} GHz, through loss at {fg} GHz):");
        for tr in &o.trials {
            match &tr.error {
                None => println!(
                    "  {:>7.1} dB {:>7.3} dB  {}",
                    tr.worst_rl,
                    tr.il,
                    viaopt::describe(&tr.setup)
                ),
                Some(e) => println!(
                    "  {:>21}  {}: {e}",
                    "not buildable",
                    viaopt::describe(&tr.setup)
                ),
            }
        }
        println!(
            "Front runners solved again {} (worst return loss to {fg} GHz):",
            if goal.accurate.is_some() {
                "accurately, on grids refined to convergence"
            } else {
                "on a finer grid"
            }
        );
        for (k, (setup, rl)) in o.confirmed.iter().enumerate() {
            println!("  {rl:>7.1} dB  {}", viaopt::describe(setup));
            if let Some(v) = o.verdicts.get(k) {
                println!("{v}");
            }
        }
        let (s0, _) = viaopt::judge(&o.start, fg);
        let (s1, il) = viaopt::judge(&o.best, fg);
        println!(
            "Best: {}\n  worst return loss {s1:.1} dB (was {s0:.1} dB), {il:.3} dB through at {fg} GHz",
            viaopt::describe(&o.best_setup)
        );
        let title = format!("Via {} to {} (optimised)", names(v.from), names(v.to));
        for out in outs {
            let text = if out.to_ascii_lowercase().ends_with(".svg") {
                o.best.svg(&title)
            } else {
                o.best.touchstone(&title)
            };
            std::fs::write(out, text)?;
            println!("Wrote {out}");
        }
        return Ok(());
    }
    if let Some(dir) = &oems_export {
        use trace_core::openems;
        let s = openems::setup_for(&b.stackup, &v, oems_cell)?;
        let ex = openems::export(&b.stackup, &s, Path::new(dir))?;
        println!(
            "Wrote {} for openEMS ({} cells, smallest {:.2} mil): run openEMS {} in that folder, then --openems-read {dir}",
            ex.xml.display(),
            ex.cells,
            ex.cell,
            openems::MODEL
        );
        return Ok(());
    }
    let t = std::time::Instant::now();
    let last = std::cell::Cell::new(-1i32);
    let progress = |p: f64| {
        let pc = (p * 100.0) as i32 / 10 * 10;
        if pc > last.get() {
            last.set(pc);
            eprint!("\r  solving… {pc}%");
        }
    };
    let r = if let Some(tol) = &accurate {
        let c = fdtd::converge(&b.stackup, &v, tol, &progress)?;
        eprintln!();
        println!("Accurate solve:\n{}", c.verdict());
        c.best
    } else if check {
        let mc = fdtd::check_mesh(&b.stackup, &v, &progress)?;
        eprintln!();
        println!("Grid check: {}", mc.verdict());
        mc.fine
    } else {
        fdtd::solve_with(&b.stackup, &v, &progress)?
    };
    eprintln!(
        "\r  solved: {} cells, {} steps, {:.1} s",
        r.cells,
        r.steps,
        t.elapsed().as_secs_f64()
    );
    println!(
        "Traces: {:.2} mil ({:.1} ohm) in, {:.2} mil ({:.1} ohm) out; stub {:.1} mil{}",
        r.w[0],
        r.z0[0],
        r.w[1],
        r.z0[1],
        r.stub,
        if r.stub > 0.5 {
            format!(
                " (bare quarter-wave {:.1} GHz)",
                fdtd::stub_resonance_ghz(r.stub, 3.8)
            )
        } else {
            String::new()
        }
    );
    if let Some(z) = r.z_via {
        println!("Via impedance: {z:.1} ohm (as a TDR would show it)");
    }
    let kind = if r.z_ref > 60.0 { "Sdd" } else { "S" };
    println!(
        "  {:>7}  {:>9}  {:>9}  {:>9}",
        "GHz",
        format!("{kind}11 dB"),
        format!("{kind}21 dB"),
        "deg"
    );
    let n = r.f.len();
    let ranged = r.err11.len() == n && r.err21.len() == n;
    for k in (0..n).filter(|k| (k + 1) % (n / 16).max(1) == 0) {
        println!(
            "  {:>7.2}  {:>9.2}  {:>9.3}  {:>9.1}{}",
            r.f[k],
            r.s11[k].db(),
            r.s21[k].db(),
            r.s21[k].deg(),
            if ranged {
                let (_, a, b) = fdtd::db_range(r.s11[k], r.err11[k]);
                let (_, c, d) = fdtd::db_range(r.s21[k], r.err21[k]);
                format!("   S11 {a:.1} to {b:.1}, S21 {c:.3} to {d:.3}")
            } else {
                String::new()
            }
        );
    }
    println!("Physics check: {}", fdtd::quality(&r).summary());
    if let Some((f, db)) = r.notch() {
        println!("Stub resonance: {kind}21 dips to {db:.1} dB at {f:.2} GHz");
    }
    let worst = (0..n)
        .max_by(|&a, &b| r.s11[a].abs().total_cmp(&r.s11[b].abs()))
        .unwrap_or(0);
    println!(
        "Worst return loss {:.1} dB at {:.2} GHz",
        r.s11[worst].db(),
        r.f[worst]
    );
    for note in &r.notes {
        println!("Note: {note}");
    }
    if let Some(len_mil) = feed {
        // The via with `len_mil` of its own traces each side: the traces'
        // loss from the 2D field solver (per leg for a pair).
        let lines: Vec<Option<trace_core::field::Line>> = [(v.from, r.w[0]), (v.to, r.w[1])]
            .iter()
            .map(|&(l, w)| {
                geo.get(l as usize)
                    .and_then(|g| trace_core::field::single(g, w))
            })
            .collect();
        println!(
            "With {:.0} mil ({:.2} in) of trace each side ({kind}21, dB):",
            len_mil,
            len_mil / 1000.0
        );
        println!(
            "  {:>7}  {:>9}  {:>9}  {:>9}",
            "GHz", "via", "traces", "total"
        );
        for k in (0..n).filter(|k| (k + 1) % (n / 8).max(1) == 0) {
            let f = r.f[k] * 1e9;
            let tr: f64 = lines
                .iter()
                .flatten()
                .map(|l| l.db_per_in(f, 0.02, Some(v.rough_um)) * len_mil / 1000.0)
                .sum();
            let via = r.s21[k].db();
            println!(
                "  {:>7.2}  {:>9.3}  {:>9.3}  {:>9.3}",
                r.f[k],
                via,
                -tr,
                via - tr
            );
        }
    }
    let title = format!(
        "{} via, {} to {}",
        Path::new(file)
            .file_stem()
            .map_or(String::new(), |s| s.to_string_lossy().into_owned()),
        names(v.from),
        names(v.to)
    );
    if !field_outs.is_empty() && r.fields.is_empty() {
        return Err("a field map (.gif) needs --fields GHz".into());
    }
    for out in &field_outs {
        use trace_core::emfield::Quantity;
        let many = r.fields.len() > 1;
        for m in &r.fields {
            let path = if many {
                let (stem, ext) = out.rsplit_once('.').unwrap_or((out.as_str(), "svg"));
                format!("{stem}_{:.2}GHz.{ext}", m.f_ghz)
            } else {
                out.clone()
            };
            if path.to_ascii_lowercase().ends_with(".gif") {
                let k = match &field_plane {
                    Some(p) => p
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| n.checked_sub(1))
                        .filter(|&n| n < m.planes.len())
                        .or_else(|| {
                            let p = p.to_ascii_lowercase();
                            m.planes
                                .iter()
                                .position(|q| q.name.to_ascii_lowercase().contains(&p))
                        })
                        .ok_or(format!(
                            "no plane {p}; planes: {}",
                            m.planes
                                .iter()
                                .enumerate()
                                .map(|(i, q)| format!("{} {}", i + 1, q.name))
                                .collect::<Vec<_>>()
                                .join("; ")
                        ))?,
                    None => m
                        .planes
                        .iter()
                        .position(|q| matches!(q.cut, trace_core::emfield::Cut::Xz { .. }))
                        .unwrap_or(0),
                };
                std::fs::write(&path, m.gif(k, field_q, field_db, 24))?;
                println!(
                    "Saved {path}: {} of {} through one cycle at {:.2} GHz",
                    field_q.label(),
                    m.planes[k].name,
                    m.f_ghz
                );
            } else {
                std::fs::write(&path, m.svg(&Quantity::ALL, field_db))?;
                println!(
                    "Saved {path}: field maps at {:.2} GHz ({} planes), per 1 W in",
                    m.f_ghz,
                    m.planes.len()
                );
            }
            for (i, p) in m.planes.iter().enumerate() {
                let peak = |q: Quantity| {
                    p.values(q, None)
                        .into_iter()
                        .filter(|v| v.is_finite())
                        .fold(0.0f64, f64::max)
                };
                println!(
                    "  plane {}: {:<48} |E| {:>9} V/m  |H| {:>9} A/m  J {:>9} A/m",
                    i + 1,
                    p.name,
                    trace_core::emfield::si(peak(Quantity::E)),
                    trace_core::emfield::si(peak(Quantity::H)),
                    trace_core::emfield::si(peak(Quantity::Current))
                );
            }
        }
    }
    // The FEM result goes beside the Touchstone, as <name>_fem.s2p.
    let fem_out = outs
        .iter()
        .find(|o| !o.to_ascii_lowercase().ends_with(".svg"))
        .map(|o| match o.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem}_fem.{ext}"),
            None => format!("{o}_fem.s2p"),
        });
    for o in outs {
        let low = o.to_ascii_lowercase();
        if low.ends_with(".svg") {
            std::fs::write(o, r.svg(&title))?;
        } else {
            std::fs::write(o, r.touchstone(&title))?;
        }
        println!("Saved {o}");
    }
    if fem_check {
        fem_compare(&b.stackup, &v, &r, fem_dof, fem_out.as_deref())?;
    }
    if oems_check {
        openems_compare(
            &b.stackup,
            &v,
            &r,
            &title,
            file,
            oems_cell,
            oems_dir.as_deref(),
            oems_read.as_deref(),
            oems_exe.as_deref(),
        )?;
    }
    Ok(())
}

/// Sweep frequencies: `n` points from `fmin` (0: start at fmax/n) to fmax.
fn sweep_points(fmin: f64, fmax: f64, n: usize) -> Vec<f64> {
    let n = n.max(2);
    if fmin <= 0.0 {
        (1..=n).map(|k| fmax * k as f64 / n as f64).collect()
    } else {
        (0..n)
            .map(|k| fmin + (fmax - fmin) * k as f64 / (n - 1) as f64)
            .collect()
    }
}

/// Solves the via `v` with the 3D FEM solver (adaptive, second order) and
/// compares it with the FDTD result `r`.
fn fem_compare(
    stackup: &trace_core::Stackup,
    v: &trace_core::fdtd::ViaSetup,
    r: &trace_core::fdtd::ViaResult,
    max_dof: Option<usize>,
    out: Option<&str>,
) -> Res {
    use trace_core::fem3d;
    let model = fem3d::via(stackup, v)?;
    if std::env::var_os("TRACE_FEM_DEBUG").is_some() {
        eprintln!("{model:#?}");
    }
    let fmax = v.fmax_ghz;
    if render_model(&model, None, "Via (3D FEM model)")? {
        return Ok(());
    }
    let setup = fem3d::Setup {
        fields: render_ask(fmax),
        f_adapt: fmax,
        sweep: {
            // TRACE_FEM_SWEEP=n: other sweep points (quick checks).
            let n: usize = std::env::var("TRACE_FEM_SWEEP")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(100);
            (1..=n).map(|k| fmax * k as f64 / n as f64).collect()
        },
        z_ref: Some(r.z_ref),
        max_unknowns: max_dof.unwrap_or(650_000),
        max_passes: std::env::var("TRACE_FEM_PASSES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10),
        // TRACE_FEM_SOLVER=direct|iter forces a linear solver.
        iterative: match std::env::var("TRACE_FEM_SOLVER").as_deref() {
            Ok("direct") => Some(false),
            Ok("iter") => Some(true),
            _ => None,
        },
        // TRACE_FEM_INTERP=0 solves every sweep point.
        interp_tol: std::env::var("TRACE_FEM_INTERP")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.005),
        ..fem3d::Setup::default()
    };
    println!("3D FEM check (HFSS-style: adaptive tetrahedra, second-order elements, wave ports):");
    let t0 = std::time::Instant::now();
    let s = fem3d::solve(&model, &setup, |l| {
        eprintln!("  {l}");
        true
    })?;
    if s.fields.is_some() {
        render_model(&model, s.fields.as_ref(), "Via (3D FEM)")?;
    }
    println!(
        "  {} after {} passes, {} tetrahedra, {} unknowns, {:.0} s; port Z0 {:.1} / {:.1} ohm",
        if s.converged {
            "converged"
        } else {
            "not converged"
        },
        s.passes.len(),
        s.tets,
        s.unknowns,
        t0.elapsed().as_secs_f64(),
        s.info[0][0].z0,
        s.info[0][1].z0
    );
    if s.solved.len() < s.f.len() {
        println!(
            "  interpolating sweep: {} of {} frequencies solved, the rest interpolated",
            s.solved.len(),
            s.f.len()
        );
    }
    println!("  GHz     |S11| FDTD  FEM (dB)     |S21| FDTD  FEM (dB)");
    // The table shows about ten of the points (the Touchstone has all).
    let step = s.f.len().div_ceil(10).max(1);
    let mut d11: f64 = 0.0;
    let mut d21: f64 = 0.0;
    for (k, f) in s.f.iter().enumerate() {
        if (k + 1) % step != 0 && k + 1 != s.f.len() {
            continue;
        }
        let i =
            r.f.iter()
                .enumerate()
                .min_by(|a, b| (a.1 - f).abs().total_cmp(&(b.1 - f).abs()))
                .map(|x| x.0)
                .unwrap_or(0);
        let db = |x: f64| 20.0 * x.max(1e-9).log10();
        let (a11, a21) = (r.s11[i].abs(), r.s21[i].abs());
        let (b11, b21) = (s.s[k][0].norm(), s.s[k][2].norm());
        d11 = d11.max((db(a11) - db(b11)).abs());
        d21 = d21.max((db(a21) - db(b21)).abs());
        println!(
            "  {:6.2}  {:8.2} {:8.2}        {:7.3} {:7.3}",
            f,
            db(a11),
            db(b11),
            db(a21),
            db(b21)
        );
    }
    println!(
        "  largest difference: S11 {d11:.2} dB, S21 {d21:.3} dB{}",
        if v.lossy || v.metal_loss {
            " (FEM: copper loss on every conductor, roughness included, and the laminate's Df)"
        } else {
            " (lossless)"
        }
    );
    // Lossless: any power gain or loss is the mesh's error, mostly at the
    // ports. Lossy: only gain is (loss is real).
    let worst =
        s.s.iter()
            .map(|m| {
                let p = m[0].norm_sqr() + m[2].norm_sqr() - 1.0;
                if v.lossy || v.metal_loss {
                    p.max(0.0)
                } else {
                    p.abs()
                }
            })
            .fold(0.0f64, f64::max);
    if !s.converged || worst > 0.02 {
        println!(
            "  Caution: {}power balance off by up to {:.0}%: the mesh is still too coarse for \
             this model (raise --fem-dof if memory allows); trust the FDTD result",
            if s.converged { "" } else { "not converged; " },
            100.0 * worst
        );
    }
    if let Some(o) = out {
        std::fs::write(o, s.touchstone())?;
        println!("  Saved {o} (FEM; trace smith {o} draws its Smith chart)");
    }
    Ok(())
}

/// Runs (or reads) openEMS on the via `v` and compares it with Trace's `r`.
#[allow(clippy::too_many_arguments)]
fn openems_compare(
    stackup: &trace_core::Stackup,
    v: &trace_core::fdtd::ViaSetup,
    r: &trace_core::fdtd::ViaResult,
    title: &str,
    file: &str,
    cell: f64,
    dir: Option<&str>,
    read: Option<&str>,
    exe: Option<&str>,
) -> Res {
    use trace_core::openems;
    let default_dir = format!(
        "{}_openems",
        Path::new(file)
            .file_stem()
            .map_or("via".into(), |s| s.to_string_lossy().into_owned())
    );
    let dir = PathBuf::from(read.or(dir).unwrap_or(&default_dir));
    let t = std::time::Instant::now();
    let o = if read.is_some() {
        let s = openems::setup_for(stackup, v, cell)?;
        openems::read(stackup, &s, &dir)?
    } else {
        let exe = openems::find_exe(exe.map(Path::new)).ok_or(
            "openEMS not found: install it (C:\\openEMS) or give --openems-exe PATH, \
             or set TRACE_OPENEMS",
        )?;
        println!("openEMS: {} in {}", exe.display(), dir.display());
        let last = std::cell::Cell::new(-1i32);
        let (o, _) = openems::check(stackup, v, cell, &dir, &exe, &|p| {
            let pc = (p * 100.0) as i32 / 5 * 5;
            if pc > last.get() {
                last.set(pc);
                eprint!("\r  openEMS running… {pc}%");
            }
        })?;
        eprintln!();
        o
    };
    println!(
        "openEMS: {:.0} s, {} cells, smallest cell {:.2} mil",
        t.elapsed().as_secs_f64(),
        o.cells,
        o.cell
    );
    for n in &o.notes {
        println!("  {n}");
    }
    if let Some(z) = o.z_via {
        println!("openEMS via impedance: {z:.1} ohm");
    }
    print!("{}", openems::table(r, &o, 12, &[6.0]));
    let c = openems::compare(r, &o);
    println!("Trace vs openEMS: {}", c.summary());
    std::fs::create_dir_all(&dir)?;
    let save = |name: &str, text: String| -> Res {
        let p = dir.join(name);
        std::fs::write(&p, text)?;
        println!("Saved {}", p.display());
        Ok(())
    };
    save(
        "compare.svg",
        openems::svg(r, &o, &format!("{title}: Trace vs openEMS")),
    )?;
    save("trace.s2p", r.touchstone(title))?;
    save("openems.s2p", o.touchstone(&format!("{title} (openEMS)")))?;
    save(
        "compare.txt",
        format!(
            "{title}\nTrace vs openEMS: {}\n{}",
            c.summary(),
            openems::table(r, &o, 40, &[6.0])
        ),
    )?;
    Ok(())
}

fn check(file: &str) -> Res {
    let b = board(file)?;
    let set = (b.constraints.clone()).unwrap_or_else(|| b.imported_constraints());
    if set.groups.is_empty() {
        println!("No length, matched-length or skew rules found.");
        return Ok(());
    }
    let mil = |l: trace_core::Length| format!("{:.1}", l.mil());
    let opt = |l: Option<trace_core::Length>| l.map_or("-".to_string(), mil);
    for g in &set.groups {
        let r = b.check(g);
        println!(
            "{}  [{}]  {} nets, {} failing{}",
            g.name,
            g.members.describe(),
            r.nets.len(),
            r.failing,
            if g.enabled { "" } else { "  (disabled)" }
        );
        let l = &g.limits;
        println!(
            "  limits (mil): min {} max {} match {} skew {} vias {}",
            opt(l.min_length),
            opt(l.max_length),
            opt(l.match_tolerance),
            opt(l.max_skew),
            l.max_vias.map_or("-".into(), |v| v.to_string())
        );
        for n in r.nets.iter().filter(|n| !n.problems.is_empty()).take(20) {
            let what: Vec<&str> = n.problems.iter().map(|p| p.label()).collect();
            println!(
                "    {:<28} {:>9} mil  skew {:>7}  delta {:>7}  {}",
                clip(&n.name, 28),
                mil(n.length),
                opt(n.skew),
                opt(n.match_delta),
                what.join(", ")
            );
        }
    }
    Ok(())
}

fn view_board(file: &str, out: Option<&str>) -> Res {
    let b = board(file)?;
    let name = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let out = match out {
        Some(o) => std::path::PathBuf::from(o),
        None => Path::new(file).with_extension("trace.html"),
    };
    std::fs::write(&out, view::render(&b, &name))?;
    println!("wrote {}", out.display());
    view::open(&out);
    Ok(())
}

fn fab(file: &str, out: &str, rest: &[&str]) -> Res {
    let mut opt_check = false;
    let b = board(file)?;
    let mut opt = trace_export::FabOptions::from_board(&b);
    for a in rest {
        match *a {
            "--x1" => opt.gerber_x2 = false,
            "--drill-inch" => opt.drill_units = trace_export::DrillUnits::Inch,
            "--drill-merge" => opt.drill_merge = true,
            "--check" => opt_check = true,
            o => return Err(format!("unknown option {o}").into()),
        }
    }
    let path = Path::new(out);
    let stem = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board".into());
    let files = trace_export::fab_files(&b, &stem, &opt);
    println!(
        "mask expansion {:.3} mm, paste expansion {:.3} mm, vias {}",
        opt.mask_expansion.mm(),
        opt.paste_expansion.mm(),
        match (opt.tent_top, opt.tent_bottom) {
            (true, true) => "tented",
            (false, false) => "open both sides",
            (true, false) => "tented on top only",
            (false, true) => "tented on the bottom only",
        }
    );
    if out.to_ascii_lowercase().ends_with(".zip") {
        std::fs::write(path, trace_export::fab_zip(&files)?)?;
    } else {
        std::fs::create_dir_all(path)?;
        for f in &files {
            std::fs::write(path.join(&f.name), &f.data)?;
        }
    }
    for f in &files {
        println!("  {:<40} {:>9} bytes", f.name, f.data.len());
    }
    println!("wrote {} files to {out}", files.len());
    if opt_check {
        let src = files
            .iter()
            .map(|f| trace_gerber::SourceFile {
                name: f.name.clone(),
                data: f.data.clone(),
            })
            .collect();
        let c = trace_gerber::check(&b, src);
        println!("Read back:");
        print!("{}", c.text());
        for w in &c.warnings {
            println!("  warning: {w}");
        }
        match c.problems() {
            0 => println!("The files match the board."),
            n => return Err(format!("{n} items differ between the board and the files").into()),
        }
    }
    Ok(())
}

/// The assembly drawing as a PDF.
fn assembly(file: &str, out: &str, paper: trace_export::Paper) -> Res {
    let b = board(file)?;
    let title = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board".into());
    let pdf = trace_export::assembly_pdf(&b, &title, paper);
    std::fs::write(out, &pdf)?;
    let side = |s| b.components.iter().filter(|c| c.side == s).count();
    println!(
        "Wrote {out}: {} parts on top, {} on the bottom, {} KB",
        side(trace_core::Side::Top),
        side(trace_core::Side::Bottom),
        pdf.len().div_ceil(1024)
    );
    Ok(())
}

/// Runs an Output Job: the one given (a .traceoutjob), else the board's,
/// else every output; into the folder given, else the job's beside the
/// board.
fn outjob_cmd(file: &str, rest: &[&str]) -> Res {
    let b = board(file)?;
    let (job, dir) = match rest {
        [j, d, ..] if j.ends_with(".traceoutjob") => (Some(*j), Some(*d)),
        [j] if j.ends_with(".traceoutjob") => (Some(*j), None),
        [d] => (None, Some(*d)),
        [] => (None, None),
        _ => return Err("usage: trace outjob <board> [job.traceoutjob] [out folder]".into()),
    };
    let job = match job {
        Some(j) => trace_core::outjob::OutputJob::from_json(&std::fs::read_to_string(j)?)?,
        None => b.output_job.clone().unwrap_or_default(),
    };
    let stem = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board".into());
    let dir = match dir {
        Some(d) => std::path::PathBuf::from(d),
        None => Path::new(file)
            .parent()
            .unwrap_or(Path::new("."))
            .join(&job.folder),
    };
    let wants_models = job.outputs.iter().any(|o| {
        o.enabled
            && matches!(
                o.kind,
                trace_core::outjob::OutputKind::Step { models: true, .. }
            )
    });
    let meshed = if wants_models && !b.geometry.models.is_empty() {
        meshes(&b)
    } else {
        Vec::new()
    };
    let refs: Vec<Option<trace_export::PartModel>> = meshed
        .iter()
        .map(|m| {
            m.as_ref().map(|m| trace_export::PartModel {
                positions: &m.positions,
                indices: &m.indices,
                colors: &m.colors,
            })
        })
        .collect();
    let run = trace_export::run_job(&job, &b, &stem, &refs);
    trace_export::write_job(&run, &dir)?;
    println!("{} into {}", job.name, dir.display());
    for l in &run.lines {
        match &l.error {
            Some(e) => println!("  {:<20} {e}", l.label),
            None => println!(
                "  {:<20} {} files, {} KB",
                l.label,
                l.files,
                l.bytes.div_ceil(1024)
            ),
        }
    }
    println!("{}", run.summary());
    Ok(())
}

/// The boards of a multi-board project, read from beside it.
fn mb_boards(
    mb: &trace_core::multiboard::MultiBoard,
    dir: &Path,
) -> Vec<Option<trace_core::Board>> {
    mb.modules
        .iter()
        .map(|m| {
            let p = dir.join(&m.path);
            match board(&p.to_string_lossy()) {
                Ok(b) => Some(b),
                Err(e) => {
                    eprintln!("{}: {e}", p.display());
                    None
                }
            }
        })
        .collect()
}

/// A new multi-board project from boards, with the links guessed.
fn multiboard_new(out: &str, files: &[&str]) -> Res {
    use trace_core::multiboard::{guess_links, Module, MultiBoard};
    if files.len() < 2 {
        return Err("usage: trace multiboard --new <out.tracemb> <board> <board> [...]".into());
    }
    let dir = Path::new(out).parent().unwrap_or(Path::new("."));
    let modules: Vec<Module> = files
        .iter()
        .map(|f| {
            let p = Path::new(f);
            let rel = pathdiff(p, dir);
            Module {
                name: p
                    .file_stem()
                    .map_or("board".into(), |s| s.to_string_lossy().into_owned()),
                path: rel,
                at: [0.0; 3],
                rotation_deg: 0.0,
                flipped: false,
            }
        })
        .collect();
    let mut modules = modules;
    for i in 1..modules.len() {
        let base = modules[i].name.clone();
        let mut k = 2;
        while modules[..i].iter().any(|m| m.name == modules[i].name) {
            modules[i].name = format!("{base}_{k}");
            k += 1;
        }
    }
    let mut mb = MultiBoard {
        name: Path::new(out)
            .file_stem()
            .map_or("System".into(), |s| s.to_string_lossy().into_owned()),
        modules,
        links: Vec::new(),
    };
    let loaded = mb_boards(&mb, dir);
    let refs: Vec<Option<&trace_core::Board>> = loaded.iter().map(|b| b.as_ref()).collect();
    mb.links = guess_links(&refs);
    std::fs::write(out, mb.to_json())?;
    println!(
        "Wrote {out}: {} boards, {} links guessed",
        mb.modules.len(),
        mb.links.len()
    );
    for l in &mb.links {
        println!(
            "  {}:{} <-> {}:{} ({})",
            mb.modules[l.a.0].name,
            l.a.1,
            mb.modules[l.b.0].name,
            l.b.1,
            l.pins.label()
        );
    }
    Ok(())
}

/// A path relative to `dir` when it is under it, else as given.
fn pathdiff(p: &Path, dir: &Path) -> String {
    let abs = |x: &Path| std::fs::canonicalize(x).unwrap_or_else(|_| x.to_path_buf());
    let (p2, d2) = (abs(p), abs(dir));
    p2.strip_prefix(&d2)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| p.to_string_lossy().into_owned())
}

/// A multi-board project as one STEP assembly.
fn multiboard_step(file: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::multiboard::MultiBoard;
    let mut opt = trace_export::StepOptions::default();
    for r in rest {
        match *r {
            "--no-models" => opt.models = false,
            "--vias" => opt.vias = true,
            o => return Err(format!("unknown option {o}").into()),
        }
    }
    let mb = MultiBoard::from_json(&std::fs::read_to_string(file)?)?;
    let dir = Path::new(file).parent().unwrap_or(Path::new("."));
    let loaded = mb_boards(&mb, dir);
    let meshed: Vec<Vec<Option<trace_step::Mesh>>> = loaded
        .iter()
        .map(|b| match b {
            Some(b) if opt.models && !b.geometry.models.is_empty() => meshes(b),
            _ => Vec::new(),
        })
        .collect();
    let refs: Vec<Vec<Option<trace_export::PartModel>>> = meshed
        .iter()
        .map(|v| {
            v.iter()
                .map(|m| {
                    m.as_ref().map(|m| trace_export::PartModel {
                        positions: &m.positions,
                        indices: &m.indices,
                        colors: &m.colors,
                    })
                })
                .collect()
        })
        .collect();
    let placed: Vec<trace_export::Placed> = mb
        .modules
        .iter()
        .zip(&loaded)
        .zip(&refs)
        .filter_map(|((m, b), r)| {
            b.as_ref().map(|b| trace_export::Placed {
                board: b,
                name: &m.name,
                at: m.at,
                rotation_deg: m.rotation_deg,
                flipped: m.flipped,
                models: r,
            })
        })
        .collect();
    let (text, reps) = trace_export::to_step_assembly(&mb.name, &placed, &opt)?;
    std::fs::write(out, &text)?;
    println!("Wrote {out}: {} KB", text.len().div_ceil(1024));
    for (p, r) in placed.iter().zip(&reps) {
        match r {
            Ok(r) => println!("  {}: {} parts, {} holes", p.name, r.parts, r.holes),
            Err(e) => println!("  {}: left out ({e})", p.name),
        }
    }
    Ok(())
}

/// Checks a multi-board project and lists its system nets.
fn multiboard_cmd(file: &str) -> Res {
    use trace_core::multiboard::MultiBoard;
    let mb = MultiBoard::from_json(&std::fs::read_to_string(file)?)?;
    let dir = Path::new(file).parent().unwrap_or(Path::new("."));
    let loaded = mb_boards(&mb, dir);
    let refs: Vec<Option<&trace_core::Board>> = loaded.iter().map(|b| b.as_ref()).collect();
    println!(
        "{}: {} boards, {} links",
        mb.name,
        mb.modules.len(),
        mb.links.len()
    );
    let issues = mb.check(&refs);
    for i in &issues {
        println!(
            "  {} {}",
            if i.error { "error  " } else { "warning" },
            i.text
        );
    }
    let errors = issues.iter().filter(|i| i.error).count();
    println!("{errors} errors, {} warnings", issues.len() - errors);
    let nets = mb.system_nets(&refs);
    println!("{} system nets across boards:", nets.len());
    for n in &nets {
        let v: Vec<String> = n.iter().map(|(m, x)| format!("{m}:{x}")).collect();
        println!("  {}", v.join(" = "));
    }
    if errors > 0 {
        return Err(format!("{errors} errors").into());
    }
    Ok(())
}

/// The board and its parts as a STEP model.
fn step_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    let mut opt = trace_export::StepOptions::default();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--vias" => opt.vias = true,
            "--no-parts" => opt.parts = false,
            "--no-models" => opt.models = false,
            "--min-hole" => {
                i += 1;
                let v = rest.get(i).ok_or("--min-hole needs a size in mm")?;
                opt.min_hole = v
                    .trim_end_matches("mm")
                    .parse()
                    .map_err(|_| format!("bad --min-hole {v}"))?;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let b = board(file)?;
    let name = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board".into());
    let meshed = if opt.parts && opt.models && !b.geometry.models.is_empty() {
        meshes(&b)
    } else {
        Vec::new()
    };
    let refs: Vec<Option<trace_export::PartModel>> = meshed
        .iter()
        .map(|m| {
            m.as_ref().map(|m| trace_export::PartModel {
                positions: &m.positions,
                indices: &m.indices,
                colors: &m.colors,
            })
        })
        .collect();
    let (text, r) = trace_export::to_step_with(&b, &name, &opt, &refs)?;
    std::fs::write(out, &text)?;
    println!(
        "Wrote {out}: board {:.2} mm thick, {} holes, {} cut-outs, {} parts, {} KB",
        r.thickness,
        r.holes,
        r.cutouts,
        r.parts,
        text.len().div_ceil(1024)
    );
    if r.modelled > 0 {
        println!(
            "  {} parts with their own 3D bodies ({} of {} models read)",
            r.modelled,
            meshed.iter().filter(|m| m.is_some()).count(),
            meshed.len()
        );
    }
    if r.plated > 0 {
        println!("  {} plated edge runs as copper", r.plated);
    }
    if r.bonds > 0 {
        println!("  {} bond wires as solids", r.bonds);
    }
    if r.coins > 0 {
        println!("  {} copper coins as solids", r.coins);
    }
    if r.enclosure {
        println!("  the enclosure (floor, walls and lid)");
    }
    if r.skipped > 0 {
        println!(
            "  {} holes left out: they cross the board edge, a cut-out or another hole",
            r.skipped
        );
    }
    Ok(())
}

/// The fabrication drawing as a PDF.
fn fab_drawing(file: &str, out: &str, paper: trace_export::Paper) -> Res {
    let b = board(file)?;
    let title = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board".into());
    let pdf = trace_export::fab_drawing_pdf(&b, &title, paper);
    std::fs::write(out, &pdf)?;
    let holes = trace_export::fabdraw::drill_table(&b);
    println!(
        "Wrote {out}: {} hole sizes, {} holes, {} KB",
        holes.len(),
        holes.iter().map(|d| d.count).sum::<usize>(),
        pdf.len().div_ceil(1024)
    );
    Ok(())
}

fn odb(file: &str, out: &str) -> Res {
    let b = board(file)?;
    let opt = trace_export::FabOptions::from_board(&b);
    let path = Path::new(out);
    let job = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "board".into());
    let job = job
        .strip_suffix(".tgz")
        .or_else(|| job.strip_suffix(".TGZ"))
        .unwrap_or(&job)
        .to_string();
    let files = trace_export::odb_files(&b, &job, &opt);
    if out.to_ascii_lowercase().ends_with(".tgz") {
        std::fs::write(path, trace_export::odb_tgz(&files)?)?;
    } else {
        // The job's own folder is the one named.
        for f in &files {
            let rel = f.name.split_once('/').map(|r| r.1).unwrap_or(&f.name);
            let to = path.join(rel);
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(to, &f.data)?;
        }
    }
    let layers = files
        .iter()
        .filter(|f| f.name.ends_with("/features"))
        .count();
    let bytes: usize = files.iter().map(|f| f.data.len()).sum();
    println!(
        "wrote ODB++ job {job} to {out}: {} files, {layers} feature layers, {} parts, {} nets, {bytes} bytes",
        files.len(),
        b.components.len(),
        b.nets.len()
    );
    Ok(())
}

/// Schematic sheets (a sheet, a project or a Trace schematic) as one PDF,
/// a page per sheet; `only` keeps the sheets named (comma separated, a
/// trailing * matches a prefix).
fn schematic_pdf(file: &str, out: &str, only: Option<&str>) -> Res {
    let (sheets, _) = sheets_of(file)?;
    let keep = |file: &str| {
        // Sheet names without their extension (power.SchDoc is power).
        let name = Path::new(file)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = name.as_str();
        only.is_none_or(|l| {
            l.split(',').any(|w| {
                let w = w.trim();
                match w.strip_suffix('*') {
                    Some(pre) => name
                        .to_ascii_lowercase()
                        .starts_with(&pre.to_ascii_lowercase()),
                    None => name.eq_ignore_ascii_case(w),
                }
            })
        })
    };
    let picked: Vec<&trace_core::Sheet> =
        sheets.iter().filter(|s| keep(&s.0)).map(|s| &s.1).collect();
    if picked.is_empty() {
        return Err("no sheets to draw".into());
    }
    let title = Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::write(out, trace_export::sheets_pdf(&picked, &title))?;
    println!("wrote {out}: {} sheets", picked.len());
    Ok(())
}

fn convert(file: &str, out: &str) -> Res {
    let lower = out.to_ascii_lowercase();
    if lower.ends_with(".schlib") && is_kicad_sym(file) {
        let lib = kicad_symbols(file)?;
        std::fs::write(out, lib.write()?)?;
        println!("wrote {out}: {} symbols", lib.symbols.len());
        return Ok(());
    }
    if lower.ends_with(".step") || lower.ends_with(".stp") {
        return step_cmd(file, out, &[]);
    }
    if out.to_ascii_lowercase().ends_with(".xml") || out.to_ascii_lowercase().ends_with(".cvg") {
        let Design::Board(b) = load(file)? else {
            return Err("only boards can be written as IPC-2581".into());
        };
        let name = Path::new(file)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let (text, n) = trace_export::to_ipc2581(&b, &name);
        std::fs::write(out, text)?;
        println!("wrote {out}: IPC-2581 revision C, {n} features");
        return Ok(());
    }
    if out.to_ascii_lowercase().ends_with(".dxf") {
        let Design::Board(b) = load(file)? else {
            return Err("only boards can be written as .dxf".into());
        };
        let (text, n) = trace_export::to_dxf(&b);
        std::fs::write(out, text)?;
        println!("wrote {out}: {n} objects");
        return Ok(());
    }
    if out.to_ascii_lowercase().ends_with(".kicad_pcb") {
        let Design::Board(b) = load(file)? else {
            return Err("only boards can be written as .kicad_pcb".into());
        };
        std::fs::write(out, trace_export::to_kicad(&b))?;
        println!("wrote {out}");
        return Ok(());
    }
    if lower.ends_with(".pdf") {
        return schematic_pdf(file, out, None);
    }
    if out.to_ascii_lowercase().ends_with(".svg") {
        let Design::Sheet(sh) = load(file)? else {
            return Err("only schematic sheets can be drawn as .svg".into());
        };
        std::fs::write(out, trace_export::sheet_svg(&sh))?;
        println!("wrote {out}");
        return Ok(());
    }
    let kicad = file.to_ascii_lowercase().ends_with(".kicad_sch");
    if kicad || file.to_ascii_lowercase().ends_with(".tracesch") {
        // Every sheet, as a Trace schematic or as Altium sheets in folder
        // `out`.
        let f = if kicad {
            trace_kicad::read_schematic(file)?
        } else {
            trace_core::SchFile::load(Path::new(file))?
        };
        if lower.ends_with(".tracesch") {
            f.save(Path::new(out))?;
            println!("wrote {out}");
            return Ok(());
        }
        let from = Path::new(file).parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(out)?;
        for s in &f.sheets {
            let src = from.join(&s.file);
            let stem = Path::new(&s.file)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy();
            let original = src.is_file() && s.file.to_ascii_lowercase().ends_with(".schdoc");
            let bytes = trace_altium::write_schdoc(&s.sheet, original.then_some(src.as_path()))?;
            let to = Path::new(out).join(format!("{stem}.SchDoc"));
            std::fs::write(&to, bytes)?;
            println!("wrote {}", to.display());
        }
        return Ok(());
    }
    if out.to_ascii_lowercase().ends_with(".schdoc") {
        let Design::Sheet(sh) = load(file)? else {
            return Err("only schematic sheets can be written as .SchDoc".into());
        };
        let original = file.to_ascii_lowercase().ends_with(".schdoc");
        let bytes = trace_altium::write_schdoc(&sh, original.then(|| std::path::Path::new(file)))?;
        std::fs::write(out, bytes)?;
        println!("wrote {out}");
        return Ok(());
    }
    if out.to_ascii_lowercase().ends_with(".pcbdoc") {
        let Design::Board(b) = load(file)? else {
            return Err("only boards can be written as .PcbDoc".into());
        };
        let name = std::path::Path::new(out)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if file.to_ascii_lowercase().ends_with(".pcbdoc") {
            // Saved over the original's records: nothing it holds is lost.
            let (bytes, report) =
                trace_export::to_altium_over(std::path::Path::new(file), &b, &name)?;
            std::fs::write(out, bytes)?;
            println!("wrote {out} ({})", report.summary());
        } else {
            std::fs::write(out, trace_export::to_altium(&b, &name)?)?;
            println!("wrote {out}");
        }
        let back = trace_altium::read_pcbdoc(out)?;
        for d in trace_export::altium_rt::compare(&b, &back) {
            println!("read back differs: {d}");
        }
        return Ok(());
    }
    if lower.ends_with(".tracepcb") {
        let Design::Board(b) = load(file)? else {
            return Err("only boards can be written as .tracepcb".into());
        };
        trace_core::file::save(&b, Path::new(out))?;
        println!("wrote {out}");
        return Ok(());
    }
    let json = match load(file)? {
        Design::Board(b) => serde_json::to_string_pretty(&b)?,
        Design::Sheet(s) => serde_json::to_string_pretty(&s)?,
    };
    std::fs::write(out, json)?;
    println!("wrote {out}");
    Ok(())
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "~"
    }
}

/// Sort key so R2 comes before R10.
fn natural(s: &str) -> (String, u64) {
    let split = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
    (s[..split].to_string(), s[split..].parse().unwrap_or(0))
}

/// Options shared by `trace stitch` and `trace fence`.
struct ViaOpts {
    via: trace_core::stitch::ViaSpec,
    rules: trace_core::stitch::Rules,
}

fn layer_of(b: &Board, l: &str) -> Result<u8, String> {
    let geo = b.layer_geometry();
    l.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|&n| n < geo.len())
        .or_else(|| geo.iter().position(|g| g.name.eq_ignore_ascii_case(l)))
        .map(|n| n as u8)
        .ok_or_else(|| {
            format!(
                "no copper layer {l}; layers: {}",
                geo.iter()
                    .map(|g| g.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

fn mil_of(v: &str) -> Result<f64, String> {
    Length::parse(v)
        .map(|l| l.mil())
        .ok_or(format!("not a length: {v}"))
}

/// Reads the via and rule options it knows; returns the rest.
fn via_opts<'a>(b: &Board, rest: &[&'a str]) -> Result<(ViaOpts, Vec<&'a str>), String> {
    use trace_core::stitch::{Rules, ViaSpec};
    let mut o = ViaOpts {
        via: ViaSpec::of(b),
        rules: Rules::of(b),
    };
    let mut left = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--via" => {
                let v = val()?;
                let (p, d) = v
                    .split_once('/')
                    .ok_or("--via is pad/drill, such as 16/8 or 0.4mm/0.2mm")?;
                o.via.pad = mil_of(p)?;
                o.via.drill = mil_of(d)?;
                i += 1;
            }
            "--layers" => {
                let v = val()?;
                let (f, t) = v
                    .split_once('-')
                    .ok_or("--layers is from-to, such as 1-4 or TOP-BOTTOM")?;
                let (f, t) = (layer_of(b, f)?, layer_of(b, t)?);
                o.via.from = f.min(t);
                o.via.to = f.max(t);
                i += 1;
            }
            "--clearance" => {
                o.rules.clearance = mil_of(val()?)?;
                i += 1;
            }
            "--edge" => {
                o.rules.edge = mil_of(val()?)?;
                i += 1;
            }
            _ => left.push(a),
        }
        i += 1;
    }
    Ok((o, left))
}

fn net_of(b: &Board, name: &str) -> Result<u32, String> {
    trace_core::stitch::net_named(b, name).ok_or(format!("no net {name}"))
}

/// Applies the vias, pours touched pours again and saves.
fn save_with(
    mut b: Board,
    placed: &trace_core::stitch::Placed,
    out: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let edits = placed.edits(&b);
    for e in &edits {
        e.apply(&mut b);
    }
    if let Some(e) = trace_core::pour::repour_after(&b, &edits) {
        e.apply(&mut b);
    }
    trace_core::connectivity::analyse(&mut b);
    if out.to_ascii_lowercase().ends_with(".kicad_pcb") {
        std::fs::write(out, trace_export::to_kicad(&b))?;
    } else {
        trace_core::file::save(&b, Path::new(out))?;
    }
    Ok(())
}

fn stitch_cmd(file: &str, net: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::stitch::{stitch, StitchGoal};
    let b = board(file)?;
    let (o, rest) = via_opts(&b, rest)?;
    let mut goal = StitchGoal {
        net: net_of(&b, net)?,
        via: o.via,
        rules: o.rules,
        grid: 100.0,
        stagger: false,
        area: None,
    };
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--grid" => {
                goal.grid = mil_of(val()?)?;
                i += 1;
            }
            "--stagger" => goal.stagger = true,
            "--area" => {
                let v: Vec<f64> = val()?.split(',').map(mil_of).collect::<Result<_, _>>()?;
                if v.len() != 4 {
                    return Err("--area is x0,y0,x1,y1".into());
                }
                goal.area = Some([v[0], v[1], v[2], v[3]]);
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let p = stitch(&b, &goal)?;
    println!(
        "{}: {:.1}/{:.1} mil vias, layers {}-{}, every {:.0} mil{}",
        b.nets[goal.net as usize].name,
        goal.via.pad,
        goal.via.drill,
        goal.via.from + 1,
        goal.via.to + 1,
        goal.grid,
        if goal.stagger { ", staggered" } else { "" }
    );
    println!("{}", p.summary());
    save_with(b, &p, out)?;
    println!("saved {out}");
    Ok(())
}

fn fence_cmd(file: &str, nets: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::stitch::{fence, fence_pitch, ground_net, FenceGoal};
    let b = board(file)?;
    let (o, rest) = via_opts(&b, rest)?;
    let nets: Vec<u32> = nets
        .split(',')
        .map(|n| net_of(&b, n.trim()))
        .collect::<Result<_, _>>()?;
    let mut ground = None;
    let (mut ghz, mut pitch, mut gap, mut rows) = (6.0, None, None, 1);
    let mut on: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--ground" => ground = Some(net_of(&b, val()?)?),
            "--ghz" => {
                ghz = val()?
                    .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                    .parse()
                    .map_err(|_| "--ghz takes a number")?
            }
            "--pitch" => pitch = Some(mil_of(val()?)?),
            "--gap" => gap = Some(mil_of(val()?)?),
            "--rows" => rows = val()?.parse().map_err(|_| "--rows takes a number")?,
            "--on" => {
                on = val()?
                    .split(',')
                    .map(|l| layer_of(&b, l.trim()))
                    .collect::<Result<_, _>>()?
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 2;
    }
    let ground = ground
        .or_else(|| ground_net(&b))
        .ok_or("no ground net found; give --ground")?;
    // The highest effective Er the fenced tracks see sets the wavelength.
    let er = trace_core::stitch::fence_eeff(&b, &nets, &on);
    let mut rules = o.rules;
    // A fence via need only reach the ground plane.
    rules.min_layers = 1;
    let goal = FenceGoal {
        nets: nets.clone(),
        ground,
        pitch: pitch.unwrap_or_else(|| fence_pitch(ghz, er)),
        gap: gap.unwrap_or(rules.clearance),
        rows,
        layers: on,
        via: o.via,
        rules,
    };
    let p = fence(&b, &goal)?;
    println!(
        "fence of {} vias ({:.1}/{:.1} mil) beside {}: every {:.1} mil{}, {:.1} mil from the track edge",
        b.nets[ground as usize].name,
        goal.via.pad,
        goal.via.drill,
        nets.iter()
            .map(|&n| b.nets[n as usize].name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        goal.pitch,
        if pitch.is_none() {
            format!(" (a twentieth of a wavelength at {ghz} GHz, effective Er {er:.2})")
        } else {
            String::new()
        },
        goal.gap.max(goal.rules.clearance)
    );
    println!("{}", p.summary());
    save_with(b, &p, out)?;
    println!("saved {out}");
    Ok(())
}

fn nets_list(b: &Board, v: &str) -> Result<Vec<u32>, String> {
    v.split(',').map(|n| net_of(b, n.trim())).collect()
}

/// Applies edits, pours touched pours again and saves.
fn save_edits(
    mut b: Board,
    edits: Vec<trace_core::edit::Edit>,
    out: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    for e in &edits {
        e.apply(&mut b);
    }
    if let Some(e) = trace_core::pour::repour_after(&b, &edits) {
        e.apply(&mut b);
    }
    trace_core::connectivity::analyse(&mut b);
    if out.to_ascii_lowercase().ends_with(".kicad_pcb") {
        std::fs::write(out, trace_export::to_kicad(&b))?;
    } else {
        trace_core::file::save(&b, Path::new(out))?;
    }
    Ok(())
}

fn autoroute_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::autoroute::{autoroute, unroute, Goal};
    let mut b = board(file)?;
    let mut goal = Goal::default();
    let mut rip = false;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--nets" => {
                goal.nets = Some(nets_list(&b, val()?)?);
                i += 1;
            }
            "--layers" => {
                let v: Result<Vec<u8>, String> = val()?
                    .split(',')
                    .map(|x| {
                        x.trim()
                            .parse::<u8>()
                            .ok()
                            .filter(|&n| n >= 1)
                            .map(|n| n - 1)
                            .ok_or(format!("not a layer number: {x}"))
                    })
                    .collect();
                goal.layers = Some(v?);
                i += 1;
            }
            "--width" => {
                goal.width = Some(mil_of(val()?)?);
                i += 1;
            }
            "--clearance" => {
                goal.clearance = Some(mil_of(val()?)?);
                i += 1;
            }
            "--via" => {
                let v = val()?;
                let (d, h) = v
                    .split_once('/')
                    .ok_or(format!("--via wants pad/drill: {v}"))?;
                let num = |x: &str| {
                    x.trim()
                        .parse::<f64>()
                        .map_err(|_| format!("not a number: {x}"))
                };
                goal.via = Some((num(d)?, num(h)?));
                i += 1;
            }
            "--via-cost" => {
                goal.via_cost = val()?.parse().map_err(|_| "--via-cost wants mil")?;
                i += 1;
            }
            "--poured" => goal.skip_poured = false,
            "--unroute" => rip = true,
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    if rip {
        let nets = goal.nets.clone().ok_or("--unroute needs --nets")?;
        let mut n = 0;
        for net in nets {
            let edits = unroute(&b, net);
            n += edits.len();
            for e in &edits {
                e.apply(&mut b);
            }
        }
        trace_core::connectivity::analyse(&mut b);
        println!("took up {n} tracks, arcs and vias");
    }
    let t = std::time::Instant::now();
    let (edits, r) = autoroute(&b, &goal);
    println!(
        "{} (layers {}) in {:.1} s",
        r.summary(),
        r.layers
            .iter()
            .map(|l| (l + 1).to_string())
            .collect::<Vec<_>>()
            .join(","),
        t.elapsed().as_secs_f64()
    );
    for o in r.open.iter().take(20) {
        let p = &b.geometry.pads;
        let name = |i: usize| {
            let q = &p[i];
            let part = q
                .component
                .and_then(|c| b.components.get(c as usize))
                .map_or("", |c| c.designator.as_str());
            format!("{part}.{}", q.name)
        };
        println!(
            "  open: {} {} - {}",
            b.nets.get(o.net as usize).map_or("?", |n| n.name.as_str()),
            name(o.from),
            name(o.to)
        );
    }
    save_edits(b, edits, out)?;
    println!("saved {out}");
    Ok(())
}

fn teardrops_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::teardrop::{add, remove, TeardropGoal};
    let b = board(file)?;
    let mut goal = TeardropGoal::of(&b);
    let mut take_off = false;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        let num = |v: &str| v.parse::<f64>().map_err(|_| format!("not a number: {v}"));
        match a {
            "--nets" => {
                goal.nets = nets_list(&b, val()?)?;
                i += 1;
            }
            "--smd" => goal.smd_pads = true,
            "--no-vias" => goal.vias = false,
            "--no-th" => goal.th_pads = false,
            "--length" => {
                goal.length = num(val()?)?;
                i += 1;
            }
            "--width" => {
                goal.width = num(val()?)?.clamp(0.1, 1.0);
                i += 1;
            }
            "--clearance" => {
                goal.clearance = mil_of(val()?)?;
                i += 1;
            }
            "--remove" => take_off = true,
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    if take_off {
        let n = b.geometry.polygons.iter().filter(|p| p.teardrop).count();
        let edits: Vec<_> = remove(&b).into_iter().collect();
        println!("{n} teardrops removed");
        save_edits(b, edits, out)?;
    } else {
        let t = add(&b, &goal);
        println!("{}", t.summary());
        let edits = t.edits(&b);
        save_edits(b, edits, out)?;
    }
    println!("saved {out}");
    Ok(())
}

/// Part indices from a comma-separated list of designators.
fn part_list(b: &Board, parts: &str) -> Result<Vec<usize>, String> {
    parts
        .split(',')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| {
            b.components
                .iter()
                .position(|c| c.designator.eq_ignore_ascii_case(d))
                .ok_or(format!("no part {d}"))
        })
        .collect()
}

fn reuse_cmd(file: &str, block: &str, anchor: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::reuse::{match_block, replicate};
    let b = board(file)?;
    let parts = part_list(&b, block)?;
    let anchor = *part_list(&b, anchor)?.first().ok_or("no anchor part")?;
    let mut margin = Length::from_mm(1.0);
    let mut clear = true;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--keep-routing" => clear = false,
            "--margin" => {
                let v = rest.get(i + 1).ok_or("--margin needs a length")?;
                margin = Length::parse(v).ok_or(format!("not a length: {v}"))?;
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let m = match_block(&b, &parts, anchor)?;
    for &(s, t) in &m.pairs {
        println!(
            "  {} -> {}",
            b.components[s].designator, b.components[t].designator
        );
    }
    let (edits, r) = replicate(&b, &m, margin, clear);
    println!("{}", r.summary());
    save_edits(b, edits, out)?;
    println!("saved {out}");
    Ok(())
}

/// Each of the board's part models meshed, where the reader manages it in
/// half a minute.
fn meshes(b: &trace_core::Board) -> Vec<Option<trace_step::Mesh>> {
    trace_step::mesh_all(b.geometry.models.iter().map(|m| m.step.clone()).collect())
}

fn clear3d_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::clear3d::{check, Goal, ModelMesh};
    let b = board(file)?;
    let mut goal = Goal::default();
    let mut models = true;
    let mut i = 0;
    let len = |i: usize, name: &str| -> Result<f64, String> {
        let v = rest.get(i + 1).ok_or(format!("{name} needs a length"))?;
        Ok(Length::parse(v).ok_or(format!("not a length: {v}"))?.mm())
    };
    while i < rest.len() {
        match rest[i] {
            "--no-models" => models = false,
            "--no-estimate" => goal.estimate = false,
            "--no-edge" => goal.edge = false,
            "--clearance" => {
                goal.clearance = len(i, "--clearance")?;
                i += 1;
            }
            "--max-top" => {
                goal.max_top = Some(len(i, "--max-top")?);
                i += 1;
            }
            "--max-bottom" => {
                goal.max_bottom = Some(len(i, "--max-bottom")?);
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let meshed = if models { meshes(&b) } else { Vec::new() };
    if models && !meshed.is_empty() {
        println!(
            "{} of {} part models read",
            meshed.iter().filter(|m| m.is_some()).count(),
            meshed.len()
        );
    }
    let refs: Vec<Option<ModelMesh>> = meshed
        .iter()
        .map(|m| {
            m.as_ref().map(|m| ModelMesh {
                positions: &m.positions,
                indices: &m.indices,
            })
        })
        .collect();
    let r = check(&b, &refs, &goal);
    for issue in &r.issues {
        let at = issue.at(&b);
        println!(
            "  {:<9} {}  at {:.2}, {:.2} mm",
            issue.kind(),
            issue.describe(&b),
            at[0],
            at[1]
        );
    }
    println!("{}", r.summary());
    Ok(())
}

fn nettie_cmd(file: &str, parts: &str, out: &str, tie: bool) -> Res {
    let mut b = board(file)?;
    let names: Vec<String> = part_list(&b, parts)?
        .into_iter()
        .map(|i| b.components[i].designator.clone())
        .collect();
    trace_core::nettie::set(&mut b, &names, tie);
    let ties = trace_core::nettie::ties(&b);
    let mut list: Vec<&str> = ties
        .iter()
        .map(|&i| b.components[i].designator.as_str())
        .collect();
    list.sort_unstable();
    println!(
        "net ties: {}",
        if list.is_empty() {
            "none".to_string()
        } else {
            list.join(" ")
        }
    );
    save_edits(b, Vec::new(), out)?;
    println!("saved {out}");
    Ok(())
}

fn testpoints_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::testpoint::{assign, mark, report_csv, Sides, TestGoal};
    let b = board(file)?;
    let mut goal = TestGoal::default();
    let (mut out, mut report) = (None, None);
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        let len = |v: &str| Length::parse(v).ok_or(format!("not a length: {v}"));
        match a {
            "--top" => goal.sides = Sides::Top,
            "--both" => goal.sides = Sides::Both,
            "--smd" => goal.smd_pads = true,
            "--no-vias" => goal.vias = false,
            "--no-th" => goal.th_pads = false,
            "--tented" => goal.tented = true,
            "--fresh" => goal.keep = false,
            "--size" | "--spacing" | "--clearance" | "--edge" => {
                let l = len(val()?)?;
                match a {
                    "--size" => goal.min_size = l,
                    "--spacing" => goal.spacing = l,
                    "--clearance" => goal.part_clearance = l,
                    _ => goal.edge = l,
                }
                i += 1;
            }
            "--report" => {
                report = Some(val()?);
                i += 1;
            }
            o if !o.starts_with("--") && out.is_none() => out = Some(o),
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let r = assign(&b, &goal);
    let (top, bottom) = r.points.iter().fold(
        (0, 0),
        |(t, b), p| {
            if p.top {
                (t + 1, b)
            } else {
                (t, b + 1)
            }
        },
    );
    println!(
        "{} of {} nets have a probe point ({:.1} %): {} on the top, {} on the bottom",
        r.nets - r.missing.len(),
        r.nets,
        r.coverage(),
        top,
        bottom
    );
    let mut why: std::collections::BTreeMap<&str, usize> = Default::default();
    for (_, w) in &r.missing {
        *why.entry(w).or_default() += 1;
    }
    for (w, n) in &why {
        println!("  {n} nets: {w}");
    }
    for (net, w) in r.missing.iter().take(20) {
        let name = b.nets.get(*net as usize).map_or("?", |n| n.name.as_str());
        println!("    {name}: {w}");
    }
    if r.missing.len() > 20 {
        println!("    ... and {} more (see --report)", r.missing.len() - 20);
    }
    if let Some(p) = report {
        std::fs::write(p, report_csv(&b, &r.points, &r.missing))?;
        println!("wrote {p}");
    }
    if let Some(o) = out {
        let edits: Vec<_> = mark(&b, &r.points).into_iter().collect();
        save_edits(b, edits, o)?;
        println!("saved {o}");
    }
    Ok(())
}

/// Sheets with their file names, and the Trace schematic they came from.
type Sheets = (
    Vec<(String, trace_core::Sheet)>,
    Option<trace_core::SchFile>,
);

/// The sheets of a `.SchDoc`, a `.PrjPcb` or a Trace schematic, with
/// their file names and, for a Trace schematic, the file itself.
fn sheets_of(file: &str) -> Result<Sheets, Box<dyn std::error::Error>> {
    let p = Path::new(file);
    let name = |q: &Path| {
        q.file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    match p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("tracesch") => {
            let f = trace_core::SchFile::load(p)?;
            let v = f
                .sheets
                .iter()
                .map(|s| (s.file.clone(), s.sheet.clone()))
                .collect();
            Ok((v, Some(f)))
        }
        Some("kicad_sch") => {
            let f = trace_kicad::read_schematic(p)?;
            let v = f
                .sheets
                .iter()
                .map(|s| (s.file.clone(), s.sheet.clone()))
                .collect();
            Ok((v, Some(f)))
        }
        Some("prjpcb") => {
            let dir = p.parent().unwrap_or(Path::new("."));
            let text = String::from_utf8_lossy(&std::fs::read(p)?).into_owned();
            let mut v = Vec::new();
            for l in text.lines() {
                let Some(doc) = l.trim().strip_prefix("DocumentPath=") else {
                    continue;
                };
                let q = dir.join(doc.replace('\\', std::path::MAIN_SEPARATOR_STR));
                if q.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("schdoc"))
                    && q.is_file()
                {
                    v.push((name(&q), trace_altium::read_schdoc(&q)?));
                }
            }
            if v.is_empty() {
                return Err(format!("{file} lists no schematic sheets that exist").into());
            }
            Ok((v, None))
        }
        Some("schdoc") => Ok((vec![(name(p), trace_altium::read_schdoc(p)?)], None)),
        _ => Err(format!("{file}: expected a .SchDoc, .PrjPcb, .kicad_sch or .tracesch").into()),
    }
}

fn swap_cmd(file: &str, part: &str, a: &str, b: &str, out: &str) -> Res {
    let b0 = board(file)?;
    let i = b0
        .components
        .iter()
        .position(|c| c.designator.eq_ignore_ascii_case(part))
        .ok_or(format!("no part {part}"))?;
    let s = trace_core::swap::swap_pads(&b0, &[((i, a.to_string()), (i, b.to_string()))])?;
    println!("{}", s.summary(&b0));
    save_edits(b0, s.edits, out)?;
    println!("saved {out}");
    Ok(())
}

/// How the sheets' nets join: `--scope`, else the Trace schematic's or
/// the project's setting.
fn scope_of(
    file: &str,
    saved: &Option<trace_core::SchFile>,
    given: Option<&str>,
) -> Result<trace_core::hier::Scope, Box<dyn std::error::Error>> {
    use trace_core::hier::Scope;
    if let Some(g) = given {
        return Scope::parse(g).ok_or_else(|| {
            format!("--scope takes automatic, flat, hierarchical, strict or global, not {g}").into()
        });
    }
    if let Some(f) = saved {
        return Ok(f.scope);
    }
    if file.to_ascii_lowercase().ends_with(".prjpcb") {
        return Ok(trace_altium::project_scope(file));
    }
    Ok(Scope::Automatic)
}

/// `--scope X` among the options, and the options left.
fn take_scope<'a>(rest: &[&'a str]) -> Result<(Option<&'a str>, Vec<&'a str>), String> {
    let mut left = Vec::new();
    let mut scope = None;
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "--scope" {
            scope = Some(*rest.get(i + 1).ok_or("--scope needs a value")?);
            i += 2;
            continue;
        }
        left.push(rest[i]);
        i += 1;
    }
    Ok((scope, left))
}

fn netlist_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::eco::{write_netlist, NetlistFormat};
    let (given, rest) = take_scope(rest)?;
    let (mut out, mut net, mut part, mut protel) = (None, None, None, false);
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--net" => {
                net = Some(
                    rest.get(i + 1)
                        .ok_or("--net needs a name")?
                        .to_ascii_uppercase(),
                );
                i += 1;
            }
            "--part" => {
                part = Some(
                    rest.get(i + 1)
                        .ok_or("--part needs a designator")?
                        .to_ascii_uppercase(),
                );
                i += 1;
            }
            "--protel" => protel = true,
            o if o.starts_with("--") => return Err(format!("unknown option {o}").into()),
            o => out = Some(o),
        }
        i += 1;
    }
    protel |= out.is_some_and(|o| o.to_ascii_lowercase().ends_with(".net"));
    if protel && (net.is_some() || part.is_some()) {
        return Err("--net and --part are for the text list, not a .NET file".into());
    }
    let (sheets, saved) = sheets_of(file)?;
    let scope = scope_of(file, &saved, given)?;
    let refs: Vec<&trace_core::Sheet> = sheets.iter().map(|s| &s.1).collect();
    let names: Vec<&str> = sheets.iter().map(|s| s.0.as_str()).collect();
    let format = if protel {
        NetlistFormat::Protel
    } else {
        NetlistFormat::Text
    };
    let mut text = write_netlist(&refs, Some(&names), scope, format);
    if !protel && (net.is_some() || part.is_some()) {
        text = text
            .lines()
            .filter(|l| {
                let (name, pins) = l.split_once('\t').unwrap_or((l, ""));
                net.as_ref().is_none_or(|w| name.to_ascii_uppercase() == *w)
                    && part.as_ref().is_none_or(|w| {
                        pins.split(' ')
                            .any(|p| p.rsplit_once('.').is_some_and(|(d, _)| d == w))
                    })
            })
            .map(|l| format!("{l}\n"))
            .collect();
    }
    match out {
        Some(o) => {
            std::fs::write(o, &text)?;
            let nets = if protel {
                text.matches("(\n").count()
            } else {
                text.lines().count()
            };
            println!("{nets} nets to {o}");
        }
        None => print!("{text}"),
    }
    Ok(())
}

/// `trace spice <sheets> <out.cir> [op | tran STEP STOP [START [MAXSTEP]] |
/// ac N START STOP] [--sim ltspice] [--lib FILE]... [--startup]
/// [--load-step NODE:I1:I2:AT[:RISE[:WIDTH]]] [--power KEY=VAL,...]
/// [--meas LINE]... [--sweep PART=V1,V2,...]... [--run [v(node)...]]`: the sheets as a SPICE deck for
/// ngspice or LTspice; with --run, solved there, the vectors written
/// beside it as CSV and, with --power, the power measurements printed.
fn spice_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::spice::{self, Analysis, Options, Sim};
    use trace_core::spice_meas::{self, PowerSetup};
    let (given, rest) = take_scope(rest)?;
    let num = |s: Option<&&str>, what: &str| -> Result<f64, String> {
        let s = s.ok_or(format!("spice: give {what}"))?;
        spice::number(s).ok_or(format!("spice: {what} {s:?} is not a number"))
    };
    let is_num =
        |s: Option<&&str>| s.is_some_and(|s| !s.starts_with("--") && spice::number(s).is_some());
    let (mut analysis, used) = match rest.first().copied() {
        None => (Analysis::Op, 0),
        Some(x) if x.starts_with("--") => (Analysis::Op, 0),
        Some("op") => (Analysis::Op, 1),
        Some("tran") => {
            let step = num(rest.get(1), "the time step")?;
            let stop = num(rest.get(2), "the stop time")?;
            let mut used = 3;
            let mut start = 0.0;
            let mut max_step = 0.0;
            if is_num(rest.get(3)) {
                start = num(rest.get(3), "the start time")?;
                used = 4;
                if is_num(rest.get(4)) {
                    max_step = num(rest.get(4), "the largest step")?;
                    used = 5;
                }
            }
            (
                Analysis::Tran {
                    step,
                    stop,
                    start,
                    max_step,
                    startup: false,
                },
                used,
            )
        }
        Some("ac") => (
            Analysis::Ac {
                per_decade: rest
                    .get(1)
                    .and_then(|s| s.parse().ok())
                    .ok_or("spice: ac needs points a decade")?,
                start: num(rest.get(2), "the start frequency")?,
                stop: num(rest.get(3), "the stop frequency")?,
            },
            4,
        ),
        Some(o) => return Err(format!("spice: unknown analysis {o} (op, tran, ac)").into()),
    };
    let mut rest = &rest[used..];
    let mut opts = Options::default();
    let mut power: Option<PowerSetup> = None;
    // --fra: (f1, f2, points, amplitude, settle, cycles).
    let mut fra: Option<(f64, f64, usize, f64, f64, f64)> = None;
    let mut run = false;
    let mut want: Vec<&str> = Vec::new();
    let mut sweeps: Vec<(String, Vec<String>)> = Vec::new();
    let mut tols = String::new();
    let mut tol_method: Option<trace_core::spice_tol::Method> = None;
    let mut seed = 1u64;
    while let Some(&a) = rest.first() {
        let val = |what: &str| -> Result<&str, String> {
            rest.get(1)
                .copied()
                .ok_or(format!("spice: {a} needs {what}"))
        };
        match a {
            "--sim" => {
                opts.sim = match val("ngspice or ltspice")?.to_ascii_lowercase().as_str() {
                    "ngspice" => Sim::Ngspice,
                    "ltspice" | "lt" => Sim::LTspice,
                    o => {
                        return Err(
                            format!("spice: unknown simulator {o} (ngspice, ltspice)").into()
                        )
                    }
                };
                rest = &rest[2..];
            }
            "--ltspice" => {
                opts.sim = Sim::LTspice;
                rest = &rest[1..];
            }
            "--lib" => {
                opts.libs.push(val("a model file")?.to_string());
                rest = &rest[2..];
            }
            "--meas" => {
                let l = val("a line (\".meas tran vavg AVG v(out) FROM=1m TO=2m\")")?;
                opts.extra.push(l.to_string());
                rest = &rest[2..];
            }
            "--loop" | "--fra" => {
                let v = val(if a == "--loop" {
                    "PART:PIN"
                } else {
                    "PART:PIN:F1:F2:N[:AMP[:SETTLE[:CYCLES]]]"
                })?;
                let p: Vec<&str> = v.split(':').collect();
                if p.len() < 2 {
                    return Err(format!("spice: {a} PART:PIN...").into());
                }
                opts.loop_break = Some((p[0].to_string(), p[1].to_string()));
                if a == "--fra" {
                    let n = |i: usize, d: f64| -> Result<f64, String> {
                        match p.get(i) {
                            Some(s) => spice::number(s)
                                .ok_or(format!("spice: --fra: {s:?} is not a number")),
                            None => Ok(d),
                        }
                    };
                    if p.len() < 5 {
                        return Err("spice: --fra PART:PIN:F1:F2:N[:AMP[:SETTLE[:CYCLES]]]".into());
                    }
                    fra = Some((
                        n(2, 0.0)?,
                        n(3, 0.0)?,
                        n(4, 10.0)? as usize,
                        n(5, 0.01)?,
                        n(6, 1e-3)?,
                        n(7, 10.0)?,
                    ));
                    run = true;
                }
                rest = &rest[2..];
            }
            "--sweep" => {
                let v = val("PART=V1,V2,... (\"V1=DC 9,DC 12,DC 16\")")?;
                let (d, vals) = v.split_once('=').ok_or("spice: --sweep PART=V1,V2,...")?;
                let vals: Vec<String> = vals
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if vals.is_empty() {
                    return Err("spice: --sweep PART=V1,V2,... needs values".into());
                }
                sweeps.push((d.trim().to_string(), vals));
                run = true;
                rest = &rest[2..];
            }
            "--rth" => {
                let v = val("PARTS=K/W (\"D1 Q1=60\")")?;
                let r = trace_core::spice_thermal::parse_rth(v)
                    .map_err(|e| format!("spice: --rth: {e}"))?;
                let ps = power.get_or_insert_with(|| PowerSetup {
                    tol: 0.01,
                    ..Default::default()
                });
                for (p, x) in r {
                    ps.rth.retain(|q| !q.0.eq_ignore_ascii_case(&p));
                    ps.rth.push((p, x));
                }
                rest = &rest[2..];
            }
            "--tol" => {
                tols += val("PARTS=TOL% (\"R1 R2=1%\")")?;
                tols.push('\n');
                rest = &rest[2..];
            }
            "--mc" => {
                use trace_core::spice_tol::Method;
                let v = val("RUNS[:gauss]")?;
                let (n, g) = match v.split_once(':') {
                    Some((n, "gauss")) => (n, true),
                    Some(_) => return Err("spice: --mc RUNS[:gauss]".into()),
                    None => (v, false),
                };
                let n: usize = n
                    .parse()
                    .map_err(|_| format!("spice: --mc: {n:?} is not a number of runs"))?;
                tol_method = Some(if g {
                    Method::Gauss(n)
                } else {
                    Method::Uniform(n)
                });
                run = true;
                rest = &rest[2..];
            }
            "--wc" => {
                tol_method = Some(trace_core::spice_tol::Method::WorstCase);
                run = true;
                rest = &rest[1..];
            }
            "--seed" => {
                seed = val("a number")?
                    .parse()
                    .map_err(|_| "spice: --seed takes a whole number")?;
                rest = &rest[2..];
            }
            "--startup" => {
                if let Analysis::Tran { startup, .. } = &mut analysis {
                    *startup = true;
                }
                rest = &rest[1..];
            }
            "--load-step" => {
                let v = val("NODE:I1:I2:AT[:RISE[:WIDTH]]")?;
                let p: Vec<&str> = v.split(':').collect();
                if p.len() < 4 {
                    return Err("spice: --load-step NODE:I1:I2:AT[:RISE[:WIDTH]]".into());
                }
                let n = |i: usize, d: f64| -> Result<f64, String> {
                    match p.get(i) {
                        Some(s) => spice::number(s)
                            .ok_or(format!("spice: --load-step: {s:?} is not a number")),
                        None => Ok(d),
                    }
                };
                let at = n(3, 0.0)?;
                opts.extra.push(spice_meas::load_step_line(
                    p[0],
                    n(1, 0.0)?,
                    n(2, 0.0)?,
                    at,
                    n(4, 1e-6)?,
                    n(5, 0.0)?,
                ));
                let ps = power.get_or_insert_with(Default::default);
                ps.step_at = Some(at);
                if !ps.loads.iter().any(|l| l == "I_LSTEP") {
                    ps.loads.push("I_LSTEP".into());
                }
                if ps.out.is_empty() {
                    ps.out = p[0].to_string();
                }
                rest = &rest[2..];
            }
            "--power" => {
                let ps = power.get_or_insert_with(|| PowerSetup {
                    tol: 0.01,
                    ..Default::default()
                });
                if ps.tol == 0.0 {
                    ps.tol = 0.01;
                }
                for kv in val("out=NODE,in=V1,load=R1+R2,sw=NODE,l=L1,from=,to=,tol=%")?.split(',')
                {
                    let (k, v) = kv
                        .split_once('=')
                        .ok_or(format!("spice: --power: {kv} is not KEY=VALUE"))?;
                    let n = || {
                        spice::number(v).ok_or(format!("spice: --power {k}: {v:?} is not a number"))
                    };
                    match k {
                        "out" => ps.out = v.to_string(),
                        "in" => ps.input = Some(v.to_string()),
                        "load" => ps.loads.extend(v.split('+').map(|s| s.to_string())),
                        "sw" => ps.sw = Some(v.to_string()),
                        "l" => ps.inductor = Some(v.to_string()),
                        "from" => ps.from = Some(n()?),
                        "to" => ps.to = Some(n()?),
                        "tol" => ps.tol = n()? / 100.0,
                        "ambient" => ps.ambient = Some(n()?),
                        _ => {
                            return Err(format!(
                            "spice: --power: unknown key {k} (out, in, load, sw, l, from, to, tol, ambient)"
                        )
                            .into())
                        }
                    }
                }
                rest = &rest[2..];
            }
            "--run" => {
                run = true;
                rest = &rest[1..];
                while let Some(&w) = rest.first() {
                    if w.starts_with("--") {
                        break;
                    }
                    want.push(w);
                    rest = &rest[1..];
                }
            }
            o => return Err(format!("spice: unknown option {o}").into()),
        }
    }
    if let Some(ps) = &power {
        if ps.out.is_empty() {
            return Err("spice: --power needs out=NODE".into());
        }
        if !matches!(analysis, Analysis::Tran { .. }) {
            return Err("spice: --power and --load-step need a tran analysis".into());
        }
    }
    let (sheets, saved) = sheets_of(file)?;
    let scope = scope_of(file, &saved, given)?;
    let refs: Vec<&trace_core::Sheet> = sheets.iter().map(|s| &s.1).collect();
    let names: Vec<&str> = sheets.iter().map(|s| s.0.as_str()).collect();
    let title = std::path::Path::new(file)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let asc = out.to_ascii_lowercase().ends_with(".asc");
    if asc {
        opts.sim = spice::Sim::LTspice;
    }
    let d = spice::deck_with(&title, &refs, Some(&names), scope, &analysis, &opts);
    if asc {
        // An LTspice schematic: the deck built for LTspice, laid out.
        let (asc, _) = trace_core::spice_asc::sheets_to_asc(
            &title,
            &refs,
            Some(&names),
            scope,
            &analysis,
            &opts,
        );
        std::fs::write(out, asc)?;
    } else {
        std::fs::write(out, &d.text)?;
    }
    println!(
        "{out}: for {}, {} elements, {} nodes; {} parts left out",
        opts.sim.name(),
        d.elements,
        d.nodes.len(),
        d.skipped.len()
    );
    for (p, why) in d.skipped.iter().take(20) {
        println!("  {p}: {why}");
    }
    if d.skipped.len() > 20 {
        println!("  … and {} more", d.skipped.len() - 20);
    }
    if !d.models.is_empty() && opts.sim == Sim::Ngspice && opts.libs.is_empty() {
        println!(
            "  models {}: ngspice needs them from a library (--lib FILE); LTspice knows its own",
            d.models.join(", ")
        );
    }
    if !run {
        return Ok(());
    }
    let exe = opts.sim.find().ok_or(opts.sim.not_found())?;
    let dir = std::env::temp_dir().join(format!("trace_spice_{}", std::process::id()));
    opts.raw = Some(dir.join("out.raw"));
    let tols =
        trace_core::spice_tol::parse_tols(&tols).map_err(|e| format!("spice: --tol: {e}"))?;
    if tol_method.is_some() != !tols.is_empty() {
        return Err("spice: --tol goes with --mc RUNS or --wc".into());
    }
    if tol_method.is_some() && !sweeps.is_empty() {
        return Err("spice: --sweep and --mc/--wc run one at a time".into());
    }
    if !sweeps.is_empty() || tol_method.is_some() {
        if power.is_none() && fra.is_none() {
            return Err(
                "spice: --sweep, --mc and --wc need --power (or --load-step) or --fra".into(),
            );
        }
        let missing: Vec<&str> = sweeps
            .iter()
            .map(|(p, _)| p.as_str())
            .filter(|p| {
                !d.placed
                    .iter()
                    .any(|x| x.designator.eq_ignore_ascii_case(p))
                    && !d.skipped.iter().any(|(x, _)| x.eq_ignore_ascii_case(p))
            })
            .collect();
        if !missing.is_empty() {
            return Err(
                format!("spice: --sweep: no part {} in the deck", missing.join(", ")).into(),
            );
        }
        let corners = match tol_method {
            Some(m) => {
                let f = trace_core::spice_tol::factors(&tols, m, seed)?;
                trace_core::spice_tol::runs(&d, &tols, &f)?
            }
            None => spice_meas::corners(&sweeps),
        };
        let total = corners.len();
        let fra = fra.map(|(f1, f2, n, amp, settle, cycles)| spice_meas::FraSpec {
            freqs: trace_core::spice_loop::log_freqs(f1, f2, n),
            amp,
            settle,
            cycles,
            max_step: match analysis {
                Analysis::Tran { max_step, .. } => max_step,
                _ => 0.0,
            },
        });
        let results = spice_meas::run_corners(
            opts.sim,
            &exe,
            &dir,
            &opts,
            &analysis,
            &corners,
            power.as_ref(),
            fra.as_ref(),
            |o, an| spice::deck_with(&title, &refs, Some(&names), scope, an, o),
            |k, n| {
                if let Some(c) = corners.get(k) {
                    let what: Vec<String> = c.iter().map(|(p, v)| format!("{p}={v}")).collect();
                    eprintln!("corner {}/{n}: {}", k + 1, what.join(" "));
                }
                true
            },
        );
        let _ = std::fs::remove_dir_all(&dir);
        let (head, lines) = spice_meas::corner_table(&corners, &results);
        if tol_method.is_some() {
            use trace_core::spice_tol as st;
            let sp = st::spreads(&results);
            let (h, l) = st::spread_table(&sp);
            print!("{}", spice_meas::table_text(&h, &l));
            let failed = results.iter().filter(|r| r.is_err()).count();
            if failed > 0 {
                println!("{failed} of {total} runs failed");
            }
            for s in &sp {
                let at = |i: usize| {
                    corners[i]
                        .iter()
                        .map(|(p, v)| format!("{p}={v}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                println!(
                    "  {} lowest at {}; highest at {}",
                    s.name,
                    at(s.at_min),
                    at(s.at_max)
                );
            }
        } else {
            print!("{}", spice_meas::table_text(&head, &lines));
        }
        let p = std::path::Path::new(out);
        let csv = p.with_file_name(format!(
            "{}_{}.csv",
            p.file_stem()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default(),
            if tol_method.is_some() {
                "runs"
            } else {
                "corners"
            }
        ));
        std::fs::write(&csv, spice_meas::table_csv(&head, &lines))?;
        println!("{}: {total} runs", csv.display());
        return Ok(());
    }
    if let Some((f1, f2, n, amp, settle, cycles)) = fra {
        use trace_core::spice_loop as sl;
        let max_step = match analysis {
            Analysis::Tran { max_step, .. } => max_step,
            _ => 0.0,
        };
        let freqs = sl::log_freqs(f1, f2, n);
        let res = sl::fra(
            opts.sim,
            &exe,
            &dir,
            &freqs,
            amp,
            settle,
            cycles,
            max_step,
            |inj, an| {
                let o = Options {
                    inject: inj.to_string(),
                    ..opts.clone()
                };
                spice::deck_with(&title, &refs, Some(&names), scope, an, &o)
            },
            |k, total| {
                eprintln!("fra: {k}/{total}");
                true
            },
        );
        let _ = std::fs::remove_dir_all(&dir);
        return loop_out(out, &res?);
    }
    let d = spice::deck_with(&title, &refs, Some(&names), scope, &analysis, &opts);
    let res = spice::run_with(opts.sim, &exe, &d.text, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    let (r, _log) = res?;
    if let (Analysis::Tran { stop, .. }, Some(&last)) = (&analysis, r.axis().last()) {
        if last < 0.999 * stop {
            eprintln!(
                "warning: {} stopped at {last:e} s of {stop:e} s: it could not converge (time step too small)",
                opts.sim.name()
            );
        }
    }
    if let (Some((a, b)), true) = (&d.loop_nodes, r.complex) {
        let t = trace_core::spice_loop::from_ac(&r, a, b)
            .ok_or(format!("spice: no v({a}) or v({b}) in the results"))?;
        loop_out(out, &t)?;
    }
    if let Some(ps) = &power {
        println!("power ({}):", ps.out);
        for (k, v) in spice_meas::power_report(&r, &d, ps)? {
            println!("  {k:<34} {v}");
        }
    } else {
        for (n, v) in &r.measures {
            println!("  .meas {n} = {v:e}");
        }
    }
    let pick: Vec<usize> = if want.is_empty() {
        (0..r.names.len()).collect()
    } else {
        let mut v = vec![0];
        for w in &want {
            let i = r
                .names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(w))
                .ok_or(format!(
                    "spice: no vector {w} (have {})",
                    r.names.join(", ")
                ))?;
            v.push(i);
        }
        v
    };
    let csv = std::path::Path::new(out).with_extension("csv");
    let mut t = String::new();
    let head: Vec<String> = pick
        .iter()
        .flat_map(|&i| {
            let n = &r.names[i];
            if r.complex && i > 0 {
                vec![format!("{n} dB"), format!("{n} deg")]
            } else {
                vec![n.clone()]
            }
        })
        .collect();
    t += &head.join(",");
    t.push('\n');
    let npts = r.values.first().map_or(0, |v| v.len());
    for k in 0..npts {
        let row: Vec<String> = pick
            .iter()
            .flat_map(|&i| {
                let c = r.values[i][k];
                if r.complex && i > 0 {
                    vec![
                        format!("{:.4}", 20.0 * c[0].hypot(c[1]).max(1e-30).log10()),
                        format!("{:.3}", c[1].atan2(c[0]).to_degrees()),
                    ]
                } else {
                    vec![format!("{:e}", c[0])]
                }
            })
            .collect();
        t += &row.join(",");
        t.push('\n');
    }
    std::fs::write(&csv, &t)?;
    println!(
        "{}: {} ({} points, {} vectors)",
        csv.display(),
        r.plot,
        npts,
        pick.len()
    );
    if npts == 1 {
        for &i in &pick {
            println!("  {} = {:e}", r.names[i], r.values[i][0][0]);
        }
    }
    Ok(())
}

/// Prints a loop gain's margins and writes it beside `out` as
/// `<out>_loop.csv` (Hz, dB, degrees).
fn loop_out(out: &str, t: &[(f64, trace_core::spice_loop::C)]) -> Res {
    use trace_core::spice_loop as sl;
    let m = sl::margins(t);
    println!("loop gain:");
    for (k, v) in sl::report(&m) {
        println!("  {k:<20} {v}");
    }
    let ph = sl::phases(t);
    let mut s = String::from("Hz,dB,deg\n");
    for ((f, c), p) in t.iter().zip(&ph) {
        s += &format!("{f:e},{:.4},{p:.3}\n", sl::db(*c));
    }
    let p = std::path::Path::new(out);
    let csv = p.with_file_name(format!(
        "{}_loop.csv",
        p.file_stem()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    ));
    std::fs::write(&csv, s)?;
    println!("{}: {} points", csv.display(), t.len());
    Ok(())
}

fn erc_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::erc::{check_with, summary, Level};
    let (given, rest) = take_scope(rest)?;
    let all = rest.contains(&"--all");
    if let Some(o) = rest.iter().find(|a| **a != "--all") {
        return Err(format!("unknown option {o}").into());
    }
    let t = std::time::Instant::now();
    let (sheets, saved) = sheets_of(file)?;
    let scope = scope_of(file, &saved, given)?;
    let refs: Vec<&trace_core::Sheet> = sheets.iter().map(|s| &s.1).collect();
    let names: Vec<&str> = sheets.iter().map(|s| s.0.as_str()).collect();
    let v = check_with(&refs, &names, scope);
    let shown = if all { v.len() } else { v.len().min(60) };
    for i in &v[..shown] {
        println!(
            "{:7}  {:24}  {:>8.0} {:>8.0}  {}",
            if i.level == Level::Error {
                "error"
            } else {
                "warning"
            },
            sheets[i.sheet].0,
            i.at[0],
            i.at[1],
            i.text
        );
    }
    if shown < v.len() {
        println!("  ... {} more (--all lists them)", v.len() - shown);
    }
    let drawings: Vec<&trace_core::Drawing> = refs.iter().map(|s| &s.drawing).collect();
    println!(
        "{} sheets, nets joined {}: {} in {:.2} s",
        sheets.len(),
        scope.resolve(&drawings).label().to_lowercase(),
        summary(&v),
        t.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Prints the sheet tree and how many project nets the sheets make.
fn hierarchy_cmd(file: &str, rest: &[&str]) -> Res {
    use trace_core::hier;
    let (given, rest) = take_scope(rest)?;
    if let Some(o) = rest.first() {
        return Err(format!("unknown option {o}").into());
    }
    let (sheets, saved) = sheets_of(file)?;
    let scope = scope_of(file, &saved, given)?;
    let drawings: Vec<&trace_core::Drawing> = sheets.iter().map(|s| &s.1.drawing).collect();
    let names: Vec<&str> = sheets.iter().map(|s| s.0.as_str()).collect();
    let j = hier::join(&drawings, Some(&names), scope);
    for (s, depth) in j.tree.order() {
        let d = drawings[s];
        let count =
            |k: trace_core::schematic::TagKind| d.tags.iter().filter(|t| t.kind == k).count();
        println!(
            "{}{}  ({} sheet symbols, {} ports, {} sheet entries)",
            "  ".repeat(depth),
            names[s],
            d.links.len(),
            count(trace_core::schematic::TagKind::Port),
            count(trace_core::schematic::TagKind::SheetEntry),
        );
    }
    for (s, name) in names.iter().enumerate() {
        let ch: Vec<&str> = j
            .instances
            .iter()
            .filter(|i| i.sheet == s && !i.suffix.is_empty())
            .map(|i| i.suffix.as_str())
            .collect();
        if !ch.is_empty() {
            println!(
                "{name} is placed {} times; its parts are named R1_{} and so on",
                ch.len(),
                ch.join(", R1_")
            );
        }
    }
    for &(s, li) in &j.missing {
        println!(
            "missing: {} places {}",
            names[s], drawings[s].links[li].file
        );
    }
    let joined = |names: Option<&[&str]>| {
        trace_core::eco::netlist_in(&drawings, names, scope)
            .iter()
            .filter(|n| n.pins.len() >= 2)
            .count()
    };
    println!(
        "{}: {} nets join two or more pins ({} if every name joined across sheets); {} sheet entries and {} ports lead nowhere",
        scope.resolve(&drawings).label(),
        joined(Some(&names)),
        joined(None),
        j.lone_entries.len(),
        j.lone_ports.len()
    );
    Ok(())
}

fn schedit_cmd(file: &str, script: &str, out: &str) -> Res {
    if !out.to_ascii_lowercase().ends_with(".tracesch") {
        return Err("the changed sheets are saved as a Trace schematic (.tracesch)".into());
    }
    let (sheets, saved) = sheets_of(file)?;
    let mut f = saved.unwrap_or_else(|| trace_core::SchFile {
        project: Path::new(file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("prjpcb"))
            .then(|| {
                Path::new(file)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .flatten(),
        sheets: sheets
            .into_iter()
            .map(|(name, sh)| trace_core::schematic::SavedSheet {
                file: name,
                synced: Some(sh.drawing.clone()),
                original: Some(sh.drawing.clone()),
                sheet: sh,
            })
            .collect(),
        ..Default::default()
    });
    f.version = env!("CARGO_PKG_VERSION").to_string();
    let text = std::fs::read_to_string(script)?;
    for l in trace_core::sch_script::run(&mut f, &text)? {
        println!("{l}");
    }
    f.save(Path::new(out))?;
    println!("saved {out}");
    Ok(())
}

fn annotate_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::annotate::{annotate, apply, AnnotateGoal, Order};
    let mut goal = AnnotateGoal::default();
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--all" => goal.all = true,
            "--down" => goal.order = Order::DownThenAcross,
            "--start" => {
                goal.start = val()?.parse().map_err(|_| "--start takes a whole number")?;
                i += 1;
            }
            "--per-sheet" => {
                goal.sheet_step = Some(
                    val()?
                        .parse()
                        .map_err(|_| "--per-sheet takes a whole number")?,
                );
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    if !out.to_ascii_lowercase().ends_with(".tracesch") {
        return Err("the annotated sheets are saved as a Trace schematic (.tracesch)".into());
    }
    let (mut sheets, saved) = sheets_of(file)?;
    let refs: Vec<&trace_core::Sheet> = sheets.iter().map(|s| &s.1).collect();
    let r = annotate(&refs, &goal);
    for x in r.iter().take(40) {
        println!("{:24}  {} -> {}", sheets[x.sheet].0, x.from, x.to);
    }
    if r.len() > 40 {
        println!("  ... {} more", r.len() - 40);
    }
    let before: Vec<trace_core::schematic::Drawing> = sheets
        .iter()
        .map(|s| trace_core::schematic::Drawing {
            images: Vec::new(),
            ..s.1.drawing.clone()
        })
        .collect();
    {
        let mut m: Vec<&mut trace_core::Sheet> = sheets.iter_mut().map(|s| &mut s.1).collect();
        apply(&mut m, &r);
    }
    let mut f = saved.unwrap_or_else(|| trace_core::SchFile {
        project: Path::new(file)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("prjpcb"))
            .then(|| {
                Path::new(file)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .flatten(),
        sheets: sheets
            .iter()
            .zip(&before)
            .map(|((name, sh), d)| trace_core::schematic::SavedSheet {
                file: name.clone(),
                sheet: sh.clone(),
                synced: Some(d.clone()),
                original: Some(d.clone()),
            })
            .collect(),
        ..Default::default()
    });
    f.version = env!("CARGO_PKG_VERSION").to_string();
    for (s, (_, sh)) in f.sheets.iter_mut().zip(&sheets) {
        s.sheet = sh.clone();
    }
    // Numbered parts renamed: now -> as on the board.
    let renamed = trace_core::annotate::component_renames(&r);
    for map in [&mut f.renames, &mut f.original_renames] {
        let was: Vec<(String, String)> = renamed
            .iter()
            .map(|(from, to)| {
                let up = from.to_ascii_uppercase();
                (to.to_ascii_uppercase(), map.get(&up).cloned().unwrap_or(up))
            })
            .collect();
        for from in renamed.keys() {
            map.remove(&from.to_ascii_uppercase());
        }
        map.extend(was);
    }
    f.save(Path::new(out))?;
    println!("{} parts renamed; saved {out}", r.len());
    Ok(())
}

fn fanout_cmd(file: &str, parts: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::fanout::{fanout, Direction, FanoutGoal, Style};
    let b = board(file)?;
    let mut idx = Vec::new();
    for d in parts.split(',').map(str::trim).filter(|d| !d.is_empty()) {
        let i = b
            .components
            .iter()
            .position(|c| c.designator.eq_ignore_ascii_case(d))
            .ok_or(format!("no part {d}"))?;
        idx.push(i);
    }
    let mut goal = FanoutGoal::of(&b, idx);
    let (o, left) = via_opts(&b, rest)?;
    goal.via = o.via;
    goal.clearance = o.rules.clearance;
    let mut i = 0;
    while i < left.len() {
        let a = left[i];
        let val = || left.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--in-pad" => goal.style = Style::InPad,
            "--inward" => goal.direction = Direction::In,
            "--no-net" => goal.no_net = true,
            "--skip-rows" => {
                goal.skip_rows = val()?
                    .parse()
                    .map_err(|_| "--skip-rows takes a whole number")?;
                i += 1;
            }
            "--width" => {
                goal.width = Some(mil_of(val()?)?);
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let f = fanout(&b, &goal);
    println!("{}", f.summary());
    let edits = f.edits(&b);
    save_edits(b, edits, out)?;
    println!("saved {out}");
    Ok(())
}

fn gloss_cmd(file: &str, out: &str, rest: &[&str]) -> Res {
    use trace_core::gloss::{gloss, GlossGoal};
    let b = board(file)?;
    let mut goal = GlossGoal::of(&b);
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i];
        let val = || rest.get(i + 1).copied().ok_or(format!("{a} needs a value"));
        match a {
            "--nets" => {
                goal.nets = nets_list(&b, val()?)?;
                i += 1;
            }
            "--no-merge" => goal.merge = false,
            "--keep-dangling" => goal.dangling = false,
            "--corners" => goal.corners = true,
            "--clearance" => {
                goal.clearance = mil_of(val()?)?;
                i += 1;
            }
            o => return Err(format!("unknown option {o}").into()),
        }
        i += 1;
    }
    let g = gloss(&b, &goal);
    println!("{}", g.summary());
    let edits = g.edits(&b);
    save_edits(b, edits, out)?;
    println!("saved {out}");
    Ok(())
}
