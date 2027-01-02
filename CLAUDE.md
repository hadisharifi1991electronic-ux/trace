# Trace: notes for Claude Code

Trace is Hadi's open-source (GPL-3.0-or-later) schematic and PCB design tool:
a Rust workspace (egui app `trace-app`, CLI `trace`), high-speed and RF
first, desktop first. Planning notes from earlier work are in PR #1
(`docs/project-archive/`, branch `claude/project-thread-yhddf3`).

## How Hadi works

- Act without asking for reversible steps (build, test, commit, push,
  install). Hadi often writes in Persian (Farsi): answer in the language of
  the message.
- After a release is installed, start the next queued item without waiting.
- Keep features lean. Priorities: 1) PCB and schematic tools, 2) accurate
  EM and thermal simulation (HFSS-like). Antenna tools are queued (see
  "Then: antenna design tools") for after the crossover.
- Tuning bends are always mitered or arcs, with user-set angle and size.
- HFSS results Hadi gives (solved projects, exported S-parameters, CSVs,
  far-field data) are the reference for Trace's 3D FEM: Trace is judged
  against them (`trace sparam compare`), never the other way round. The
  first: Project1 (28 GHz patch on air), S11 in Downloads\S11_freq_data.csv
  (dips 25.2 GHz -7.7 dB, 37.2 GHz -13.5 dB), far field in
  far_field_pattern.csv (GainTotal is linear: peak 7.66 = 8.84 dBi at theta 12); `trace fem patch28` is its
  model.
- Hadi's design files: only read what Hadi points to, never modify them.
  `C:\Users\hshar\Desktop\SDR\Altium` (SDR_Card_Final) is read-only and
  needs Hadi's OK. Test new versions on
  `C:\Users\hshar\Downloads\sbac313\Fab Data\DAC39RF12 EVM RevC_ASCII.PcbDoc`
  (TI, 16 layers, read-only), not the ADRV9026 board.
- Hadi's PC: Ryzen AI 7 350 (8C/16T), about 15 GB RAM (often only ~3 GB
  free), Radeon 860M iGPU (no CUDA). openEMS v0.37.0 at `C:\openEMS`.

## Building and releasing

- Commit as `Hadi <hadisharifi1991electronic-ux@users.noreply.github.com>`,
  never a university email. End messages with the Claude co-author line.
- CI (`.github/workflows/ci.yml`, Rust 1.97.0 pinned): `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test` on Linux and
  Windows. A full run takes 50-60 min; the full trace-core test run is
  long, so filter tests locally (`cargo test -p trace-export fab`).
- Don't run `cargo test` and a FEM run at the same time (out of memory).
- Release: bump `version` in the root `Cargo.toml` (and the workspace
  crates in `Cargo.lock`), add a `## X.Y.Z (date)` entry at the top of
  `CHANGELOG.md`, push to `master`. `release.yml` then builds the Windows
  exe onto the `dist` branch (`trace-app-<version>.exe`, `SHA256SUMS`).
  Since 0.116.1 it is the only exe (Hadi, 2026-12-03: one file): given a
  command, it runs the CLI (`trace_cli::main`) in the console it was
  started from; there is no separate `trace.exe` any more.
- Install on Hadi's PC: copy `trace-app-<version>.exe` from
  `dist` into the Trace folder under `...\Altium\Trace`, check the hashes,
  point `Desktop\Trace.lnk` (TargetPath and IconLocation) at the new exe,
  move the old `trace-app-*.exe` to the Recycle Bin.
- Screenshots on Linux: Xvfb plus `TRACE_OPEN` (`at:x,y,scale`,
  `schat:...`, `tune:...`), `LIBGL_ALWAYS_SOFTWARE=1`.

## Code graph (graphify)

Hadi (2026-12-22): use the graphify skill from now on. For questions about
the code, look in its graph first. In a new container:
`uv tool install graphifyy==0.9.132 && graphify install --platform claude`,
then in the repo `graphify update .` (20 s, code only, no key, nothing
leaves the machine) and `graphify hook install` (rebuilds after each
commit; it also writes a `.gitattributes` that is not needed: delete it).
`graphify-out/` is git-ignored; `.graphifyignore` leaves out three.js.
- `graphify def NAME`, `outline FILE`, `callers FILE:NAME`,
  `query "…" --budget 1500`; then read only those lines.
- It misses most Rust method calls across files: with `callers`, always
  read the "graph-miss" lines rg adds below it, and do not trust `tests`
  or an empty answer without a grep.

## State (2026-12-01)

- `realparts.rs`: a maker's series read from a folder of .s2p files (`Kit`, value from the name checked against the numbers); `MOUNTS` holds what each known series was measured in (planes, board, body, data-sheet loss) and is taken off the figures, checked by the ignored test `off_the_fixture`. Bodies are not in the HFSS script: their ceramic is in the makers' figures already. Never commit the makers' files.
- `master` is **0.124.24** (released 2027-01-01 at Hadi's word: isolated balun and diplexer confirmed by HFSS, board-wide via impedance, connectors on real boards, Allegro back-drills and stack-ups, 3D gradients); before it **0.124.23** (released 2026-12-31 at Hadi's word: RF circuits, SEAM8 and EBTM connectors, eye and TDR, pin delays, tuning islands, new filter kinds, reflectionless filters of real parts, log-periodic antennas, quad-ridged horns); before it **0.124.22** (released 2026-12-29 at Hadi's word: impedance matching, amplifier, load pull, exports to Keysight ADS and Momentum, via design); before it **0.124.21** (released 2026-12-29 at Hadi's word: wideband splitter, combiner, baluns, 1-18 GHz coupler, reflectionless filters, hybrids); before it **0.124.20** (released 2026-12-27 at Hadi's word: filters of every kind with HFSS correction, cavity box, board step tool, right-angle SMAs, ground vias kept in the mesh); before it **0.124.19** (released 2026-12-26 at Hadi's word: Altium export with the whole layer stack, 3D view and model checksums); before it **0.124.18** (released 2026-12-26 at Hadi's word: stack-up in the 3D view, fields versus phase, whole antenna in the 3D current picture); before it **0.124.17** (released 2026-12-26 at Hadi's word: boards with steps in 3D, STEP and Altium layer stacks, 2 x 2 proximity-patch array with its combiner, SMA on a buried line); before it **0.124.15** (released 2026-12-25 at Hadi's word: proximity-coupled patch, pad optimiser beside fine tracks and twice as fast); before it **0.124.14** (released 2026-12-25 at Hadi's word: refilled pours match KiCad's and Altium's, pad optimiser for pairs and coax pins, probe patch starting length); before it **0.124.13** (released 2026-12-25 at Hadi's word: groups take tracks along, worst return currents and their fixes, tracks step aside for parts, S11 dip certainty); before it **0.124.12** (released 2026-12-25 at Hadi's word: cut across the board, board map, layer peek, way ahead for pairs, before and after, return current, split view, unions moved in 3D, pours keep out of keepout areas); before it **0.124.11** (released 2026-12-24 at Hadi's word: net card, 3D picking, measure, moving parts and clearance in 3D, 3D follows edits, X-ray fixed, Ctrl-move takes every track on a pad); before it **0.124.10** (released 2026-12-24 at Hadi's word: routing card, alignment guides, way ahead (G), Ctrl+click lights a net, no made-up 3D parts, hand routing keeps stricter clearances); before it **0.124.9** (released 2026-12-24 at Hadi's word: PCB studio with modes, search, net lens, placement guide, F8 walk, quick bar, layer moves; Allegro Gerber import fixes; voltage drop through pins); before it **0.124.8** (released 2026-12-24 at Hadi's word: pad optimiser, edge-launch SMA with AI matching, 200-400k solves up to 12x faster); before it **0.124.7** (released 2026-12-24 at Hadi's word: 3D EM solver 4-11x faster with its own factorisation, memory guard; slot, PIFA and Vivaldi starting sizes and tuning); before it **0.124.6** (released 2026-12-23 at Hadi's word: Altium dimensions both ways; saving over an Altium board keeps back-drilled vias and designators; keepout choices; copper follows its pad's net); before it **0.124.5** (released 2026-12-23 at Hadi's word: KiCad boards, schematics, libraries and rules; parts, designators and nets edited on the board; faster rule check; every missing connection listed); before it **0.124.4** (released 2026-12-22 at Hadi's word: drawn lines, boxes and texts editable; lossless stack-up files); before it **0.124.3** (released 2026-12-18 at Hadi's word: free schematic lines, boxes and texts selectable); before it **0.124.2** (released 2026-12-18 at Hadi's word: Run Script with copper commands, sheet building (part/wire/label/net), [update] Update PCB; Altium-style track drag; sheets and board open together); before it **0.124.1** (released 2026-12-18 at Hadi's word: parts grabbed anywhere in their outline, Altium move commands (move by X/Y, flip, rotate by, swap, align to grid, arrows while dragging), wideband dielectrics in the 3D FEM and HFSS/openEMS exports, start mesh keeps to maxdof, thin metal falls back to order 1, coupled array from TRACE_OPEN); before it **0.124.0** (released 2026-12-17 at Hadi's word: Allegro strokes, colour dialog, tuning bumps round corners (pairs too), via and broadside crosstalk, PDN with every plane pair, receiver DFE and IBIS-AMI files, coupled antenna arrays, GMRES 1e-7); before it **0.123.0** (released 2026-12-16 at Hadi's word: coax ports lossless on faceted metal, offline 3D/far-field pages, schedit `symbol`, `trace fem sma_top`, SDR step 8 tools); before it **0.122.0** (released 2026-12-11: SPICE power design with LTspice, loop gain, corners, tolerances, part temperatures, .asc export; PIFA height; FEM dip between samples); before it **0.121.0** (released and installed by Hadi 2026-12-10: Altium PCB items 1-8, multi-board, Output Job, STEP models, antenna tune fixes); 0.120.10 before it. Earlier: **0.117.0** (installed by Hadi 2026-12-04; Altium PCB tools, Allegro-style PCB view, photo-real 3D, edge plating band); before it **0.116.1** (one exe; 0.116.0: edge plating, coins, enclosure; class/room
  routing clearances; wideband dielectrics, etched copper), released
  and installed by Hadi 2026-12-03 (a cloud session cannot reach the PC:
  Hadi runs a PowerShell install script; SmartScreen warns on the
  unsigned exe, Unblock-File after checking the hash); before it 0.115.0
  (antenna tools). Next work goes on `claude/next-0.115`.
- HFSS references in `...\Altium\Trace\bench\hfss-reference` (never
  commit): Hadi's patch-28GHz-Project1, rhcp-2.4GHz, patch-5GHz-inset, and
  public GitHub projects in `github\` (pyaedt-patch-antenna-showcase, MIT:
  `trace fem patch245`; a CP patch with parametric CSVs; xevozen's
  Apache-2.0 coax/waveguide/antenna models, no results). Report script
  `make_report.py` writes `bench\Trace_HFSS_validation_report.pdf`.
- In 0.112.0: `trace_core::hfss` (any
  FEM model as an HFSS IronPython script; `trace fem ... hfss=out.py`,
  `trace hfss`, `trace cutout --hfss`), `trace_core::crossover` (the
  X2AS-class model, `trace fem crossover key=value`, `ref=X2AS.S2P`), and
  a CAD look for `--render` (`--style cad`, the CLI default: white, floor
  grid, green laminate, gold copper, mm scale; `--style dark` the old one).
  Results in `...\Altium\Trace\results-0.112-x2as`.
- Solver fix (on the branch): the adaptive passes refined port faces only,
  so a uniform line's mesh impedance stepped near each port and every 3D
  FEM result had a false reflection floor near -22..-30 dB (a plain
  microstrip read S11 -25 dB). `along_axis` now refines the same edges all
  along the line behind each port: the plain microstrip reads -54..-58 dB.
  Test `uniform_microstrip_does_not_reflect`. Every crossover result before
  this fix is suspect (the "2 nH castellation inductance", the side-ground
  "5 GHz resonance").
- Crossover options so far: `launch=1` (via launch: bottom ground with a
  DC channel, RF vias ringed by ground vias, fences, necked CPWG feed),
  `side_gnd`, `stitch`, `fence`. A 6 GHz power audit (TRACE_FEM_POWER=1)
  showed 5-10% of the RF reaching the DC line's terminations in both
  designs; recheck on the fixed solver. Hadi's PC has about 3.8 GB free
  after a restart, which caps solves near 250-450k unknowns (order=1
  allows more).
- Vendor references Hadi gave (Downloads, never commit): X2AS (pdf, dxf,
  S2P), X2BS STEP, Mini-Circuits COHKI-3002+ (pdf, S4P zip), Nuvotronics
  PSTLC04SV2, TTM XMX00400R1G, Knowles DLI DDL10519. All crossovers use a
  ground bottom with a channel, ground round each RF launch, short
  verticals.

## To do (2026-11-28, in order)

1. (Done in 0.112.0: the solver fix.)
2. Patch resonances (fixed 2026-11-29, mostly): the starting grid graded
   from a copper outline to lambda/6 within 2 mm, so the fringing field
   beside a patch's edges (43% of the estimated error, in flat 10 mm
   tetrahedra) set the resonance 2-5% low. Now: fringe grid lines 1 and 3
   substrate heights outside each copper outline (dropped first, before
   any outline merges, when the grid is too big: merged first they took
   a 0.5 mm inset's slots, patch5 read 6% high), and the estimator skips
   faces on conductor sheets (their jumps are surface current). Results
   (default mesh): patch245 2.455 GHz (HFSS 2.4725, -0.7%; lambda=12:
   2.470), rhcp_wp 2.475 (HFSS 2.450, +1.0%, -22 dB vs -38), patch5 4.925
   (HFSS 5.00, -1.5%; 3 passes fit). Dips still shallower than HFSS, dS
   0.06-0.15. Ruled out: element order, pass sizing, the curl curl term,
   the radiation wall's distance (35 vs 60 mm: same dip).
   Debug: TRACE_FEM_WHERE=1 (where each pass marks, worst tetrahedra),
   TRACE_FEM_NOFRINGE=1, TRACE_FEM_SHEETJUMP=1.
   Round metal (done 2026-11-29): nodes between a cylinder's inside and
   outside snap onto its radius after every refinement, and surface edges
   over 22.5 degrees are split locally at the start (HFSS's default
   faceting). A plain 74.19 ohm coax read 76.0-76.9 at any mesh (+2.5%,
   a staircase), now 74.99 (debug_coax_round_metal). Grid lines at the
   facet angles made 0.04 x 4 mm cells and the passes' longest-edge
   closure exploded (544 marked: 14k -> 305k tetrahedra): not used.
   Wave port rectangles are hard grid lines now (merged away, rhcp's port
   had holes: shield open, 83 ohm; now 75.4). rhcp_wp gets 2 passes in
   400k unknowns and its dip is mesh noise (2.475-2.55 GHz, -10 to -22
   dB): judge it with more unknowns. Debug: TRACE_FEM_NOSNAP=1,
   TRACE_FEM_PORTDBG=1, TRACE_FEM_PORTCSV=path (the port's 2D nodes).
2a. Shallow dips (checked 2026-11-29): patch245's dip is -17 to -22 dB
   in Trace (HFSS -27.5). Zin at the dip is about 48 - j8 ohm in every
   Trace run against HFSS's 48.4 - j3.9: a capacitive offset of 4-8 ohm.
   Not the S reference (HFSS exports terminal S renormalised to 50, as
   Trace), not the port's rim (PEC as HFSS: port Z0 51.7 -> 49.3, dip
   unchanged), not the geometry (the showcase script matches bench.rs),
   not order 1 (same depth). HFSS adapts to dS 0.015 in 4-15 passes;
   Trace gets 2-3 passes in 520k unknowns at dS ~0.1, each still moving
   the resonance 0.5-1%. Done: passes grow 1.3x (HFSS's 30%) and need
   two converged passes in a row; the fringe beside copper is refined
   locally (TRACE_FEM_FRINGE=lines|none for the old grid lines or none).
   patch245 now gets 4 passes (188k -> 476k unknowns, dS 0.087 -> 0.053),
   dip 2.475 GHz (0.1%), still -20.7 dB; openEMS gives -22.7 dB, so HFSS's
   -27.5 dB null may be the outlier. patch28 converges in 8 passes: dips
   25.1 GHz (HFSS 25.2) and 38.0 (HFSS 37.17, +2.2%). patch5: 7 passes
   (dS 0.015), 4.980 GHz -28.5 dB (HFSS 5.00, -38). rhcp_wp: 4 passes,
   2.495 GHz -16.7 dB (HFSS 2.450, -38.2), its coax port's Z0 still
   jumps 75-83 ohm between passes: not converged in 450k unknowns.
2b. (Done 2026-11-29.) Interpolated sweep points are checked for
   passivity and solved when they fail; mesh jumps are caught by the two
   converged passes in a row; `trace fem waveguide` defaults to its port's
   own Z0.
3. Crossover (parked by Hadi 2026-11-29). Re-run on the fixed solver
   (results-0.114-x2as): castellations now cut flush (cast_cut), open top
   with 6 mm of air (open_top). At 450k unknowns, 3 passes: RL 17.5 /
   15.6 / 14.9 dB, IL 0.147 / 0.220 / 0.339 dB in the X2AS bands (limits
   20 / 17 / 15, 0.05 / 0.10 / 0.15; measured X2AS 29.0 / 20.0 / 17.9,
   0.017 / 0.058 / 0.093). At 6 GHz 95.3% of the RF arrives, 1.9% reaches
   the DC line's ends, 2.0% leaves the ports in other modes (surface
   waves on the board), 0.7% heats the dielectric. S21 phase -102.5 deg
   against -88.6 measured: the guessed internals are 15% long. Screening
   at 250k unknowns is useless (base reads RL 10.9 there): tune at 450k.
   Next: shorter/faster internals, the launch capacitance (clear, r_cast),
   the DC line's coupling.
4. (Done 2026-11-30.) The app's 3D model window exports HFSS and
   openEMS scripts and the 3D page (HTML), and draws in the CAD look
   (net colours, outlines) by default, Dark look selectable.
5. openEMS export of any FEM model (done 2026-11-29): `trace fem <kind>
   openems=out.py`, run with `python out.py` (writes out_openems.sNp).
   openems3d.rs (openems.rs is the via-transition check). Microstrip wave
   ports and lumped ports only (no coax port in openEMS's Python API).
   PML walls (MUR blew up), 40 cells per wavelength (20 gave nonsense).
   patch245: openEMS 2.440 GHz -22.7 dB (214k cells), HFSS 2.4725 -27.5,
   Trace 2.455-2.470. patch5: openEMS 4.900-4.925, Trace 4.925, HFSS
   5.00 (our model of it may differ: HFSS has 35 um copper).
6. Antenna tools (below).

6a. Optimisers in Trace (2026-11-30, `trace_core::optimize`, ported from
   bench/stacked/optimise.py): Bayesian (Matern 5/2 GP, UCB 2.576, as the
   bayes_opt library that beat my EI version), Nelder-Mead, CMA-ES, GA,
   PSO, pattern search; box with steps, cache, budget, a 40-calls-per-
   solve cap (methods circling seen designs hung). CLI: `trace optimize
   antenna KIND f= band=LO:HI vary=KEY:LO:HI[:STEP],... [method=]
   [budget=] [two=1]`. Dipole check: 6 solves, best len 56.8 (the
   formula's). In the Antenna window too (Optimise: method, budget, band,
   dimensions with limits, two resonances; the best is solved in full
   at the end); TRACE_OPEN=antenna:KIND:GHZ:N:opt=KEY,BUDGET tries it.
   Connector pads (2026-12-24, `padopt`, app `padwin.rs`, `trace optimize
   pad`): w, l, void, depth, via; the board as drawn is solved first. The
   port strip is the pad's whole side (a narrower one adds grid lines and
   doubles the tetrahedra). Order 2 at 180k: under the 200k full-factor
   limit, and a -30 dB low-frequency floor where order 1 at 150k has -20
   to -28. Test board, 0.5-10 GHz, as drawn / best (w 56.5, void 11, depth
   2): -7.43 / -27.57; order 2 90k -6.82 / -29.35; order 1 300k -6.58 /
   -22.61: trust the ranking, not the last dB. Not checked against HFSS.
   Since 2026-12-25 `padopt::Kind`: `Pair` (both pads, one cut-out, port
   100 ohm between them, `cutout::model` drives the lines as one odd-mode
   port; found by `mate_of`: partner net, same part, within 150 mil) and
   `Pin` (coax pin with ground pins round it: `stand_coax` puts body, PTFE
   and pin on the board, mouth a passive wave port; refused when the line is
   on the body's side). Test boards, 200k: pin at 6 GHz -9.0 dB as drawn,
   -17.2 with the planes opened 40 mil. 5 mil lines into vias beside the
   pads (CM5 J1.2) need about 400k unknowns, which `trial` raises to itself
   (to 800k at most): -8.3 dB as drawn, -16.7 with a 4 mil cut (150 s each).
   Starting mesh: `features(light)` when the full features run out of room;
   pours round a port and via clearances in planes no longer come first.
   `few`/`between`: 4 points and their mirror images at -f, not a sweep. Not checked against HFSS. TRACE_OPEN=pad:REF.PAD:LO/HI:BUDGET runs it.
   Edge launch (`edgelaunch.rs`, `launchwin.rs`, 2026-12-24, from Hadi's
   pictures of a video): edge SMA on CPWG with `steps` of (w, g, l).
   `model(false)` is what the search solves: half of it (x > 0) with a
   `Wall::Magnetic` at x = 0 (its ports are 100 ohm for 50), square coax of
   the same capacitance, vias as a wall, each width a hard mesh line (a
   dielectric box). `model(true)` is the whole round connector, for looking
   at: its coarse coax port reads 55-65 ohm, so never optimise on it. The
   pour's opening widens one gap before a wide step (`openings`), or the
   step's corner touches the pour. The given one and the best (then the next
   two, if it does not hold) are solved again at 2x the unknowns with
   `Setup.fill`: without it a pass that does not fit is dropped whole, as
   the ports' own refinement alone triples these meshes. TRACE_OPEN=launch:LO/HI:BUDGET:STEPS runs it.
   Port rules it needed (fem3d `port_2d`): a rim inside a conducting wall is
   ground, a rim on the box's own side is not; a mesh side is metal only if
   both its ends are on the same conductor (`spans`).

Then, from the README's "Limits to know" (Hadi, 2026-11-28), in this
order first:

7. Check the 3D FEM against another solver (openEMS, or HFSS scripts run
   elsewhere): self-checks missed the port-refinement bug.
8. (Done 2026-12-03.) Class- and room-aware routing: `drc::route_gaps`
   (Clearance rules between two groups of nets, or in a room) in every
   router's `Obstacles`; the largest gap that applies is kept.
9. (Done 2026-12-03.) Wideband dielectrics and etched copper:
   `StackLayer.spec_ghz` (Er/Df given there, Djordjevic-Sarkar m1=4
   m2=12 from there: `dielectric.rs`, `Line::wide_scale/at`, path loss)
   and `etch_factor` (trapezoid tracks in the 2D solver, R_dc on the mean
   width). Layer stack window: "Er/Df at GHz · etch" column. Since 2026-12-18 in the
   3D FEM too: `Model.spec_ghz` (from the stack-up in `cutout::model`, CLI
   `wideband=GHZ`), `Model::at_freq` in `assemble_mesh`/`build_at`; HFSS
   scripts get Freq expressions (`DjordjevicSarkar::hfss_exprs`, checked
   against `at` to 1e-15), openEMS the band-centre values. In stack-up
   files since 2026-12-22 (`at=`, `rough=`, `etch=`, `mask` lines). Not yet:
   drawing trapezoids.
10. (Done 2026-12-03.) Length tuning of a pair as a pair (it already was:
   `bus::tune_pair`, `tune_pair_at`); bumps round arcs: `route::Frame`
   (bumps built straight, mapped onto a track or round an arc),
   `route::tune_on`, `bus::Old` (track or arc) / `Run` / `runs_of`; pairs
   on concentric arcs; pair legs are the mapped centre line offset on the
   board (`route::offset` now trims at arc joins). Angled tracks already
   worked. Bumps carry on round corners (2026-12-17, tuning tool, net
   length and phase modes): `bus::bumps_round` (first run full, then the
   runs `bus::joined` end to end at plain corners, nearer corner first,
   same side of the route, a lead-in of height + clearance + width from
   the corner, `bus::bumps_apart`); `bus::local_bumps` moved from the
   canvas. Pair mode too (2026-12-17, `bus::tune_pair_at`: coupled runs
   joined at each end, lead-in plus the pair spacing).
11. (Done 2026-12-03, see Altium parity 1.) Complete Update PCB.

Edge-fed stacked patch with the end-launch SMA (done 2026-12-03, cloud):
l1=19.3 w1=17.7 l2=23.85 w2=30 gap=6.0 inset=1.9 edge=1 sma=1 order=1.
S11 <= -10.6 dB over 3.8-4.2 GHz (-10 dB band 3.78-4.27), realised gain
7.7 dBi, efficiency 96% (570k unknowns, 6 passes, dS 0.03: not fully
converged; pass 4 always jumps, dS 1.1). Found by two BO rounds (25 each:
w1 had to vary; one resonance can't cover 10%) and two 1% length steps.

Next after the edge-fed stacked patch's optimisation (Hadi, 2026-12-02):
PCB edge plating, copper coins, and embedding the PCB (in the layout,
the fab outputs and the 3D FEM model). "Embedding" means the board
inside a metal enclosure (Hadi, 2026-12-02), not parts buried in the
laminate. Done in the CLI and FEM model (0641d06: `trace cutout
--edge-plate --coin --enclosure`); the app's window and 3D view came
in 0.116.0. Since 2026-12-04 plated edges are drawn in the 2D view too
(`canvas::draw_edge_plating`, an orange band outside the outline) and
written to STEP (`EdgePlating<n>` copper solids, 0.025 mm, full board
height; `StepReport.plated`). Coins (copper prisms between their layers) and the enclosure (floor, walls, lid, 1 mm) are in STEP since 2026-12-09, as are the parts' own models (faceted, each model once; `to_step_with`).
Each run has a bare gold band on the top and bottom faces
(`EdgePlating.band`, default 1 mm, set in the window), as on real
edge-plated boards: drawn in 2D, 3D and STEP (`EdgePlating<n>_Top/_Bottom`).
In the fab outputs too (2026-12-04): copper on both outer layers and a mask
opening grown by the mask expansion (`EdgePlating::band_quad`, in
`plot_copper`/`plot_mask`, so Gerber, DXF, IPC-2581). The DRC checks it (`drc_more::edge_plating`, 2026-12-10).
3D view photo look (Hadi, 2026-12-04, "like a real PCB"): brighter green
mask, bare laminate showing round pads where the mask stops (the board's
SolderMaskExpansion, `drc::mask_rule`), outer via rings gold where the
rule leaves them untented, a light studio backdrop (`Options.studio`,
on by default, "Studio" checkbox).
Wire bonds (Hadi, 2026-12-04): `Board.bonds` (`WireBond`: ends, net,
diameter, metal, loop and die height; `path`, `length_mm`,
`inductance_nh` (Grover), `resistance_mohm`), in `edit::Mechanical` for
undo; Place > Bond wire (`Tool::Bond`, two clicks snapping to pads), the
Edge plating window's Bond wires list, 2D (`canvas::draw_bonds`), 3D (a
round wire, `Builder::wire`, and a ball), the .GWB bond diagram Gerber.
STEP writes each wire as a closed tube (`step::tube`, `step::mesh`); the DRC checks them (`bondcheck.rs`: on a pad, right net, length ≤ WireBond MAXLENGTH or 5 mm, gap ≥ GAP or one diameter). Since 2026-12-16 bonds join their pads in `connectivity` (`Group.bonds`), follow Update PCB (`Edit::Mechanical`), and are lumped R + L ports in `cutout::model` (part `WB<n>`, value `mR+nH`, `planar::Load::Rl`); the wire itself is not meshed.
Parts are grabbed anywhere in their outline (2026-12-17, Hadi: moving was "hidden"): `Scene::pick_for_edit` / `part_at` (box of the part's pads and silk, active side first, then the smallest; copper right under the pointer still wins), in the Select tool's click and drag. Moving a part leaves its tracks and draws thin lines to its copper (pads, vias, track ends, pour edges); Ctrl while moving drags the tracks (`Moving::stretch`): each keeps its direction and bends 45°/90° onto the pad (`Moving::dragged`). Move group (2026-12-17): Move selection by X, Y… (`App::move_by_dialog`, TRACE_OPEN=moveby:REF) and Flip selected parts (`select::flip_parts`: side change and a half turn about each part's origin); Rotate selection by… (`App::rotate_by_dialog`), Swap the two selected parts (`select::swap_parts`), Align parts to the snap grid (`select::parts_to_grid`, needs `grid_snap`). Arrows step by `grid_snap` (else `edit.nudge`), also while dragging (`Moving.kick`, an offset from the cursor). Track drag (2026-12-18, Hadi: "when I drag a trace those should move too just like Altium"): `track_drag.rs` (`dragged` for the preview in `Editing::draw`, `edits` on drop in canvas; tracks alone in the selection, else `select::move_by`); pressing on an unselected track starts it.
Run Script (2026-12-18, Hadi: "by adding the script, we can design"): `scriptwin.rs`, File > Run Script…, TRACE_OPEN=script:PATH[:run]; sections `[pcb]` (`arrange::run_with` keep=true: parts on the board count as placed; `reference FILE` for `from`; applied as `Edit::Parts` + `Edit::Shapes`), `[sch]` (`Schematics::run_script`: `sch_script::run` on `as_file()`, one undo step of the changed sheets, new sheets added), `[cmd]` (`allegro_command`). Stops at the first error. Copper in `[pcb]` (2026-12-18, `pcb_script.rs`, via `run_with`'s fallback when keep): track, via, pour, unroute, route; vias carried as InsertVia/RemoveVia (not in Prims), pours in `Edit::Shapes`. Sheet building (2026-12-18, `sch_build.rs`, `sch_script::run`'s fallback): part (R/C/L/D drawn there, a copied designator, or `box` pin list; r90 turns), wire, label, net (stub + label per pin). `[update]` (`App::script_update`, `Schematics::update_for_script`: plan + apply, synced). `open_many` opens a .tracesch and a board given together.
Hadi (2026-12-22): "don't work on any project only focus on the software" (no SDR card until asked). Hadi (2026-12-04): no routing for now. Hadi (2026-12-17): when the app work is all done, Hadi places the parts and routes the high-speed traces; Claude routes the rest.
Free schematic graphics (2026-12-18, Hadi: a sheet's drawn line could not be selected): `SchSel.shapes`/`texts`, `Drawing::is_graphic` (not a part's, wire's, tag's, junction dot or No ERC cross) and `is_free_text` (not a part's or a tag's); in select_box/all, move/turn, delete, copy/paste; picked by their edges in `hit_sel` (a click inside a frame picks nothing). Editing them (2026-12-22): `sch_graphic.rs` (`handles`, `drag_handle`, `set_words`: a text grown to lines gets a top anchor, as Altium's frames), `schview/graphic.rs` (`graphic_form` in the Navigator, Properties pane and a double-click window; the same field changed within 1 s is one undo step), `Act::Reshape`; widths are Altium's four (0/10/30/50 mil), sizes whole points (10 mil). Labels, ports and power ports too (2026-12-22): `schview/tag_form.rs` (`tag_form`, a double click unless the port hops to its other end), `trace_altium::{tag_look, restyle_tag, TagLook}` (the look found by comparing with Altium's own drawing), `Drawing::redraw_tag`/`end_used` (`sch_tag.rs`). `Schematics::tool_defaults`: what a placing tool starts with, also without the Navigator in view.
Schematic Find Text (Ctrl+F, `schfind.rs`; F3/Shift+F3; TRACE_OPEN=find:TEXT). Selected part: Description field (saved in `Symbol.description`) and a datasheet lookup (`datasheet.rs`: DuckDuckGo HTML through the system `curl`, links listed; blocked in the cloud sandbox, so untested live). Place symbol also opens .PcbLib (footprints) and Altium .SchDoc/.PrjPcb (`symlib::sheet_library`: each part used on the sheets as a symbol).
`trace schedit <sheets> <script> <out.tracesch>` (`sch_script.rs`): scripted sheet changes (dni, value, delete with the wires and labels only those parts use, copy with new designators and renamed nets, text, movetext, tidy). `tidy REF…|*` (`sch_tidy.rs`) redraws crowded symbols: pins sharing a spot drawn once ("a,b" or "xN"), the body widened only into empty space (else names shrink), lone power ports redrawn as bars, No-ERC crosses and wires following; `*` also shrinks or widens port tags. `attach REF…|*` (`sch_attach.rs`) moves a resistor, capacitor or inductor joined to an IC pin only by a label beside that pin and wires it (mirrored so the right end faces the IC; its other end's port or label moves with it), trying columns out from the label and rows about the pin, only into free space and only if every pin keeps its net and names (else it stays). Pin names that only repeat the number (Pin_3) are left off; `unclash` moves designators/values off other texts. Check the netlist is unchanged after. The ERC treats parts valued DNI/DNP as driving nothing. `redraw SHEET…|*` (`sch_redraw.rs`) rebuilds a sheet TI-style: parts with 3+ pins (and J/P/T/U/Y/X/SW parts) stay fixed and each gets its circuit: from each pin a wire, two-pin parts hanging down to GND or a label, one series part carrying the wire on (inductor/bead from a switch node into its rail first, `chain`), chains stopping at rails (power ports, names like 1P8V/VCC; _SW/_FB/_EN… are signals), a small part at a chain's end pulled into the line (`absorb`, not when it loops back, e.g. two balun footprints); 24+ pin parts get labels only and their parts go to groups; leftovers become rail groups; circuits are packed in rows under the title. Names keep their kind (a port/power port bridged by a label where needed). The sheet's pin groups and names are compared before/after (`signature`) and the sheet is left alone if anything changes (TRACE_REDRAW_KEEP=1 keeps the bad result for debugging). Only auto names (NetNN) and new N$ labels differ in the netlist. Styling commands (`sch_style.rs`, no net changes): `title`, `heading`, `note`, `titleblock | Key=Val;…` (replaces the box round a "Title:"/"Project Title:" text on every sheet), `newsheet FILE SIZE [at N] | TITLE`, `box`, `line`, `arrow`, `row` for drawn block diagrams and tables; `#` starts a comment, so never use it in cell text. `trace convert … <dir>` writes the SchDocs only: a new sheet must be added to the .PrjPcb by hand.

Real project (Hadi, 2026-12-03): redo SDR_Card_Final in Trace step by
step from the beginning (schematic, stack-up and rules, placement,
routing, checks, fab outputs), the Altium design as the reference; its
files never change. A copy goes in a private GitHub repo
(hadisharifi1991electronic-ux/sdr-card-final) attached to the cloud
session; the Trace work goes there, never in this public repo. Missing
Trace features found on the way go to the top of the Altium parity list.

Altium parity (Hadi, 2026-12-03: "add all the Altium features to
Trace"). Gaps, in order; one commit each, on the branch.
PCB items 1-8 Hadi picked on 2026-12-09 are all done on the branch
(2026-12-10): hatched pours, split planes and the Polygon Manager; DRC
Height, NetAntennae, SMD, via, acute angle, length, unpoured and
plated-edge rules (`drc_more.rs`; the limit is per kind); the IPC-7351B
footprint wizard (`fpwizard.rs`, footprint editor's Wizard…) and 3D
bodies in footprints (`Footprint.bodies`, read from PcbLib); STEP with
the parts' own models (faceted, each model once), coins and the
enclosure; the Output Job (`outjob.rs` in core and export, File >
Output Job…, `trace outjob`); back annotation (`backannot.rs`:
positional re-annotate, Update Schematic from PCB), pin swap groups
(`PinSwapGroups` part parameter) and the pin optimiser (`swap::optimise`);
unions (`union.rs`, `Board.unions`) and snippets (`snippet.rs`,
`.tracesnip`); multi-board projects (`multiboard.rs`, `.tracemb`,
`trace multiboard`, STEP assembly via `step::to_step_assembly`). Union and Output Job
changes are undoable (`Edit::Unions`, `Edit::OutputJob`); a multi-board
STEP writes each model once for all boards (`Ctx.models`).
1. (Done 2026-12-03, except footprint changes.) Update PCB: parts off
   the sheets come off the board (`Sources.keep_removed` to keep),
   tracks/arcs/vias follow pads that all go to one net
   (`connectivity::groups`, `Change::Copper`), else `Change::Split`.
2. (Done 2026-12-17.) Tracks follow a moved part (`placing::knee`,
   `Moving::dragged`, a 45°/90° bend track); push moves arcs
   (`route::Item::Arc`, `push::State::push_arc`: new radius about the
   same centre, `Line.arc_ends` follow, `Pushed.arcs`).
3. Polygon pours: hatched pours, Altium negative planes and split
   planes, a Polygon Manager (list, repour, order).
4. DRC: Height and Net Antennae rules; the rest of Altium's rule kinds.
5. Back annotation (pin and part swaps from the board to the sheets).
6. Footprint wizard (IPC-7351 chips, SOIC, QFN, BGA) and 3D bodies in
   libraries; STEP export with the parts' own models.
7. Output Job: a saved set of outputs run in one go (Gerber, drill,
   ODB++, BOM, PnP, drawings, STEP).
8. Unions and snippets; component pin and part swap groups in the UI.
9. Schematic: parameter manager (done 2026-12-10: `params.rs`, the
   schematic's Parameters… window, `schview/params.rs`,
   TRACE_OPEN=params), sheet templates (done 2026-12-10:
   `sheet_template.rs`, `.tracetpl`, `schview/template.rs`,
   TRACE_OPEN=template), SPICE simulation from the sheet (done 2026-12-10: `spice.rs`
   deck/ngspice run/raw reader, `schview/spicewin.rs`, `trace spice`,
   TRACE_OPEN=spice; R/C/L/D/V/I and `SPICE:` descriptions only).
   LTspice and power design (Hadi, 2026-12-11: "add LTspice details,
   especially for power design ... ripple, jitter, start up,
   overshoot"): `spice::Sim`, `Options` (libs, extra lines), `deck_with`,
   `read_raw_bytes` (LTspice UTF-16/binary), `run_with`, `find_ltspice`;
   C/L parasitics, Q and M; `spice_meas.rs` (ripple, start-up, switching
   and jitter, efficiency, inductor, load step; `power_report`). The
   window's Power measurements; `trace spice ... --power ... --load-step`;
   TRACE_OPEN=spice:power:STEP:STOP[:lt] (TRACE_SPICE_LIB). Checked on a
   ngspice buck (500 kHz, 92% efficiency); LTspice itself untested
   (Windows only): reader tested on made-up raw files. Loop gain
   (2026-12-11): `Options.loop_break`/`inject`, `spice_loop.rs` (AC
   `from_ac`, transient `fra`, `margins`), window's Loop gain section and
   Bode plot, CLI `--loop`/`--fra`, TRACE_OPEN=spice:power:...:fra=R1.1.
   F1.F2.N.SETTLE. Corners (2026-12-11): `Options.values` (designator,
   value) overrides, `spice_meas::corners`/`run_corners`/`corner_table`,
   CLI `--sweep PART=V1,V2`, window's Corners section. Tolerances
   (2026-12-11, Hadi: "increase the depth"): `spice_tol.rs` (parse_tols,
   scale_value, factors: uniform/Gauss/worst case, runs, spreads),
   `Placed.text`, CLI `--tol --mc N[:gauss] --wc --seed`, the window's
   Tolerances tab, TRACE_OPEN=spice:power:...:tol=R1 R2=1%;C1=20%[:wc|:mc=N]. Part
   temperatures (2026-12-11): `spice_thermal.rs` (typical_rth by
   footprint, chip_rating, parse_rth, assess), `Placed.footprint`,
   `PowerSetup.ambient/rth`, CLI `--rth`, `--power ambient=`. Test circuits in spice.rs tests (buck, two_pole_loop,
   vm_buck; `write_buck_example` writes them as .tracesch). LTspice
   .asc export (2026-12-11, `spice_asc.rs`: symbols res/cap/ind/diode/
   voltage/current/npn/nmos with pin offsets from memory of LTspice's
   .asy files, FLAGs per pin, other lines as `!` directives); not yet
   opened in LTspice itself.
10. Multi-board projects.
11. (Done 2026-12-04.) Netlist export: `trace netlist` (text, `--net`,
   `--part`; `.NET` = Protel/Altium) and the schematic Navigator's
   Netlist… button (`eco::write_netlist`).
12. (Done 2026-12-04.) Schematic PDF (Altium's Smart PDF): `trace convert
   <sheet|project|tracesch> out.pdf [--sheets a,b*]` and the Navigator's
   PDF… button (`trace_export::sheets_pdf`, Helvetica, pictures left out).
13. (Done 2026-12-04.) Net classes and PCB rules from the schematic
   (Altium's Net Class and PCB Rule directives): `TagKind::Directive`
   with `NetTag.params`, the schematic Directive tool and its
   properties, `trace_core::directive` (rules from Impedance,
   DiffImpedance, Width, Gap, Clearance, MaxLength; an Altium `Rule`
   parameter `RULEKIND=...|...` is taken whole, format not checked
   against a real Altium file), Update PCB (`Change::Rules`,
   `Edit::Classes`; classes only gain members), impedance-driven Width and
   DiffPairsRouting in `rules::Resolver` (closed-form width on the
   layer's stack-up).

14. (Done 2026-12-04, Hadi: "make the PCB view just like Allegro".)
   Allegro look (`allegro.rs`, `Studio.allegro`, View menu,
   `TRACE_LOOK=allegro`): flat colours on black (`scene::layer_color`,
   my own palette, not Allegro's defaults), grid dots (display only, no
   snap), F2/F6/F9/F10/F11/F12, Find pane (`scene::Find` in `pick`),
   command line, Done/Oops/Cancel menu. Hadi (2026-12-04): "keep
   features from Altium but only the PCB side make it like Allegro": the
   Allegro look is the default (`Studio.allegro` true), the schematic
   stays Altium's, all Altium tools and keys stay; Options and
   Visibility panes (`scene::Vis`: etch/pins off per copper layer, in
   `Scene::shows`), docked right once a session. Snap grid (2026-12-16): `App.grid_snap` (mil, 0 off; Options pane,
   `grid N|Nmm|snap`), `placing::on_grid`, `Moving::snap_to`; free route
   points and measuring too. Color dialog (2026-12-17: `App::color_dialog`,
   `Studio.colors` by look and `scene::slot_key`, Ctrl+F5, `color`,
   TRACE_OPEN=colors). Strokes (2026-12-17: Ctrl + right drag, `allegro::read_stroke`, `App::do_stroke`): a diagonal zooms to its box, Z fits, ^ undoes, V redoes. Under Xvfb, focus the window (`xdotool windowfocus`) or Ctrl does not reach egui.

   Modes (2026-12-24, Hadi: "not happy with the PCB design studio",
   prefers Allegro over Altium but "be more creative for adding tools"):
   `modes.rs`, `Studio.mode`; `Look` gives each kind of thing a strength
   and the canvas mixes its colour towards `allegro::BOARD`, opaque.
   Strip commands are menu labels run by `App::run_menu`: `menus::item`
   and `sub` are read instead of drawn while `modes::HARVEST` is set, so a
   new menu item is in the Ctrl+K search by itself (use `sub`, not
   `ui.menu_button`). Lens: `modes::lens`, `Studio.lens`.
   TRACE_OPEN=mode:KEY, search:TEXT.
- Studio tools: `placing.rs` `Moving::pull` (placement guide: `mates` pins on
  other parts, poured nets over `PLANE_PINS` left out; Weiszfeld for the best
  spot, quarter turns about the held point), card `modes::pull_lines`;
  `review.rs` the F8 walk over `drc.list` (`Mark` outlives a re-check).
  `quick.rs` the bar beside the selection (`Studio.quick`; a new `push_id`
  per selection, or a menu left open returns); core `relayer.rs`
  `to_layer` (vias in and out) and `run`.

    Reading a `.brd` (2026-12-31): stack-up from records 0x0518, else from
    the topology texts (block 0x1E, used only where the copper names are the
    board's: old versions stay in the file), else from the drawn chart
    (`trace-allegro/src/stack.rs`; laminate Er/Df there are data-sheet values
    at 10 GHz). Pairs: net -> 0x26 -> 0x2C sub 0x0103, through an extended
    net (sub 0x0005, its `next`). `examples/brdstack` prints both.
15. (Done 2026-12-04, Hadi: "make the DRC like Altium".) `drc.rs`:
   Design Rule Checker dialog (Online/Batch per `drc::Kind`, stop at N =
   500, HTML report via a save dialog: `report_html`), Rules and
   Violations panel (class / rule / violations), Reset Error Markers,
   green violation overlay (`drc::OVERLAY`) on the items' prims, ring and
   found/need text at the gap. TRACE_OPEN=drc[:dialog]. The core check
   still runs every kind (CORE_LIMIT 20000), filtered afterwards. On the
   SDR card copy it lists 374 shorts and 126 clearance violations.
   Looked into (2026-12-11): the shorts are in the file, not Trace's
   reading: P2012 (RJ45) sits turned 90 degrees from its routing (15 of 18
   pads fit the tracks turned back), tracks run through J2092's holes,
   R2057's sense tracks overlap, U2133's corner pads overlap 2.4 mil, vias
   sit in through-hole pads. Stacked copies of tracks listed each short up
   to 8 times: `check` now reports one per place (374 -> 307, 122 net
   pairs). Notes in sdr-card-final trace-notes/03-drc-shorts.md.

16. (Done 2026-12-04, Hadi: "when a clearance is set and I move a part,
   highlight the clearance round it".) While a part is dragged
   (`canvas::draw_clearance`): its ComponentClearance zone (outline
   mitred out by the largest gap; `drc::part_room`, `drc::outline_gap`),
   red with the other part and "gap < need" when closer than the rule;
   each pad grown by its net's Clearance rule (`Moving.pad_gap`), red with
   other-net copper inside it (`Scene::near`, 16-point samples, so an
   approximation). TRACE_OPEN=move:REF,dx,dy,scale for screenshots.

Also queued (PCB and schematic): nothing (the DRC Height/Net Antennae
rules, negative planes and hatched pours, STEP with the parts' models
were done 2026-12-10; corner bumps in Pair mode done 2026-12-17).

Also queued (EM and thermal):
- IBIS-AMI (2026-12-17, without running vendor executables): DFE in the
  eye (`Equaliser.dfe`/`dfe_limit`, `eye::dfe` on the cursor rows: tap j
  = cursor j, held a bit from half a bit before the sample), `ami.rs`
  (S-expression reader, `AmiModel::read`, `equaliser` maps parameters by
  name to taps/CTLE/DFE and lists the rest, `ami_files` from an .ibs's
  [Algorithmic Model]); CLI `--dfe N[@LIMIT] --ami FILE`, Path window's
  DFE taps/limit and IBIS-AMI… button (TRACE_OPEN=path:eye opens it).
  `optimise` keeps the DFE but does not use it when scoring. Not yet:
  running AMI DLLs (Windows only), GetWave/adaptation, CDR.
  (Rising/falling waveforms done 2026-12-17: `sim::edge_curve`,
  `sim::Slew`, one-waveform method, the ramp kept without them.)
- (Done 2026-12-17.) Crosstalk at vias: `xtalk::vias` (barrels as round wires returning on the nearest plane-net via, else one 200 mil off; Kb only, over the shared span), in `eye::aggressors` (VIA_REACH 100 mil); the time-domain run only notes them. (Broadside between adjacent signal layers done
  2026-12-17: `field::broadside`, `xtalk::find` with `Raw.broadside`,
  plane layers from `drc::si::Planes`.)
- (Done 2026-12-17.) PDN with every plane pair (`pdn::model`: pairs per
  supply layer, nearest ground each side, in parallel; `Cavity.pairs`).

## Next: an X2AS-style RF/DC crossover, simulated in Trace, with HFSS export

Hadi (2026-11-28): design a part similar to the TTM/Anaren Xinger **X2AS**
SMT crossover, simulate it in Trace, and add an export that HFSS can
analyse.

- X2AS: an RF line and a DC line cross in one small SMT package, without a
  multilayer board. DC-6 GHz, 50 ohm. Return loss at least 20 dB (DC-2.5 GHz),
  17 dB (2.5-3.5 GHz) and 15 dB (3.5-6 GHz). Insertion loss at most 0.05,
  0.10 and 0.15 dB over the same bands. Hadi has the datasheet
  (`X2AS.pdf`, with the mechanical outline), the vendor's DXF land pattern
  (`X2AS.dxf`, layers PCB_Top, Component_Pads, Component_Outline,
  PCB_Solder_Mask, PCB_Plated_Holes, PCB_Land_Pattern, PCB_Solder_Stencil;
  inch units) and the measured RF path S-parameters (`X2AS.S2P`,
  100-6000 MHz in 5 MHz steps, RI, 50 ohm). Ask Hadi to put them in a
  folder you can read; they are third-party files, so don't commit them to
  this public repo.
- Plan: model the crossover's own stack (RF path as a stripline or CPW
  through the body with vias to the pads, DC path crossing on another
  layer) with its footprint on a 50 ohm microstrip test board. Solve it
  with the existing 3D FEM (`trace-core` `fem3d`, `trace cutout`,
  `trace fem`), compare with `X2AS.S2P` (return loss, insertion loss, phase),
  and tune the dimensions to meet the spec.
- HFSS export: write the 3D model (stack-up materials, copper, vias, ports)
  in a form HFSS can import and solve: a STEP or SAT geometry with a
  material and port map, or better an HFSS-scripting (IronPython) `.py`
  that builds the model, assigns materials, boundaries, wave or lumped
  ports and a sweep. Offer it from the 3D model window and
  `trace hfss <board> <window|via:NET> <out.py>`.

## Then: antenna design tools (Hadi, 2026-11-28)

Queued after the crossover, in this order (estimates at the pace of
2026-11: about 2-3 days for steps 1-3, 1-2 weeks for all):

1. Far field from the 3D FEM (done 2026-11-29, `farfield.rs`): Huygens
   surface on the radiation walls (in 2 grid steps, less the ports);
   `trace fem <kind> farfield=out.csv [ff_step ff_f ff_kind ff_ref]`.
   Against HFSS: Project1 28 GHz 8.79 vs 8.84 dBi (0.11 dB rms main beam;
   HFSS's bare GainTotal column is LINEAR), patch5 4.48 vs 4.8 dBi, RHCP
   gain 7.26 vs realised 7.45 (corr 0.990), fernandodeory dipole 2.23 vs
   2.20 dBi (0.08 dB rms whole pattern), FR4 patch 6.41 vs 6.42 dBi.
   The 3D pattern is drawn in the 3D model window (`model3d.rs`,
   `set_pattern`). 2D cuts in the CLI: `ff_svg=out.svg`
   (`FarField::cuts_svg`).
   New benchmarks from public HFSS projects (fernandodeory, no licence,
   local only in bench/hfss-reference/github): `trace fem patch_fr4`
   (S11 2.490 vs 2.450 GHz, +1.6%) and `trace fem dipole len=56.825`
   (2.410 vs 2.400 GHz). Edge- and coax-fed patches read ~1.7% high:
   next accuracy target, the feed/port region. Report:
   bench/make_report_1129.py -> Trace_validation_2026-11-29.pdf.
2. PML (done 2026-11-30): `Wall::Pml(d)`, a uniaxial PML d thick inside
   the box backed by PEC, s = 1 - j sigma (rho/d)^2 with sigma for
   exp(-7) across and back; three grid cells across; not refined by the
   estimator; the Huygens box sits inside it. CLI: `shrink=MM pml=MM`
   (radiation walls without a port move in, then a PML outside). WR-90
   into 15 mm of PML: S11 -45.5 dB (test pml_absorbs_waveguide_mode).
   patch245 at 450k: 35 mm air + radiation wall 2.470 GHz -20.5 dB;
   15 mm air + radiation 2.470 -18.0; 15 mm air + 12 mm PML 2.470 -23.4
   (HFSS 2.4725 -27.5). Not yet: PML in the openEMS/HFSS exports (they
   use their own radiation boundary there), a default on for antennas.
3. Parametric antennas (done 2026-11-30 for patch_inset, patch_probe,
   stacked_patch, dipole, monopole; PIFA, slot, Vivaldi still to do):
   `trace fem antenna <kind> f=GHZ [key=mm...] [tune=N]`, antenna.rs
   `Antenna`. Formulas at 2.45 GHz against Trace's FEM: inset 2.425
   (-19 dB), dipole 2.375 with 0.47 lambda (now 0.455), monopole 2.40
   (-7 dB: its 1 mm gap port), probe patch 2.300. tune=N rescales the
   resonant size by f_dip/f: the probe patch reached 2.450 GHz in 2
   solves (-14.6 dB; the probe position is not tuned yet).
4. Arrays (done 2026-11-30): `FarField::array(&ArraySpec)`, pattern
   multiplication of the solved (isolated) element by a planar array
   factor: nx x ny, dx dy, steer (theta, phi) by progressive phase,
   taper uniform/cos/cos2, grating-lobe note; efficiency stays the
   element's. CLI: farfield=... array=4x4 [dx= dy= mm] [steer=30:0]
   [taper=cos]. 4x4 FR4 inset patches at 2.45 GHz steered to 30: peak
   theta 26 (the element's pattern pulls it in), 15.7 dBi directivity,
   12.6 dBi gain. Mutual coupling (2026-12-17): `coupled=1` (CLI) and
   the Antenna window's Solve coupled tile the element (`Model::tiled`, a
   port each, up to 25 in the app); `FieldAsk.each` keeps each port's far
   field (`Solution.embedded`, embedded element patterns),
   `farfield::combine` steers them after the solve (power accepted from
   S, efficiency the elements' weighted), `array_mismatch`,
   `active_reflection`, `scan_reflection` (0-60 deg, scan blindness);
   `FieldAsk.weights` drives all ports at once (CLI far field,
   `ff_embedded=1` for port 1 alone). Checked in the app (2026-12-17,
   TRACE_OPEN=antenna:dipole:2.45:100000:array=2x1:steer=30, ~20 min
   here): active -9.1/-8.6 dB, S21 -14.1 dB, steered pattern 5.29 dBi
   directivity / 4.68 realised, as the CLI's all-ports-driven run (5.29 /
   4.64).
5. Antenna window (done 2026-11-30, Tools > Antenna…, antwin.rs): kind,
   frequency, laminate, dimensions; solve with optional tune; S11 plot,
   dip and -10 dB band; gain, directivity, efficiency, beamwidths, polar
   cuts phi 0/90; array (nx, ny, spacing, steering, taper); 3D model
   (opens the 3D model window, now shown without a board); HFSS/openEMS
   scripts, pattern page/CSV, Touchstone. TRACE_OPEN=antenna:KIND:GHZ[:N]
   opens it solving. Checked in the app: a 2.4 GHz dipole solved at 150k
   (dip 2.388 GHz -17.9 dB); the polar cuts and array part not looked at.
   Solver fix found there: metal a lumped port drives thinner than the
   start mesh (0.5 mm dipole rods at 150k) had no tetrahedra, the port
   saw an open (S11 0 dB everywhere); now refined about it first (edges
   under 2.5x its smallest size). When that refinement hits its cap at
   order 2 with thin metal left, `solve` restarts at order 1 (2026-12-17;
   dipole at 100k: 0 dB -> -10.7 dB; TRACE_FEM_KEEP_ORDER=1 to keep it).

Queued next (Hadi, 2026-12-07: "when the weekly is reset"): optimise the
EM simulator, then more antenna features. Candidates: solver memory and
speed (more unknowns in Hadi's 3-4 GB: order=1 paths, iterative or
out-of-core solve, fewer passes to converge), the shallow-dip accuracy
gap (2a); antennas: PIFA, slot and Vivaldi kinds, probe position tuning,
PML on by default for antennas and in the HFSS/openEMS exports, mutual
coupling and array S-parameters. (Done since: PIFA, slot, Vivaldi,
probe and feed tuning, PML default for antennas; openEMS exports put
their PML outside Trace's air, 2026-12-10.)

Solver memory (2026-12-09, on the branch): order 2 uses p-multigrid
from 40k unknowns (f32 factor of the Whitney block at each frequency,
nodal-gradient coarse solve, 2 Gauss-Seidel sweeps on the rest, GMRES
restart 25) and a nested-dissection order (`nd_order`). patch245 603k
unknowns peak 3.2 GB (dip 2.475 GHz -18.3 dB), patch5 609k 3.9 GB (5.000
GHz -25.8 dB). Old paths: TRACE_FEM_PRE=full;
TRACE_FEM_GS, TRACE_FEM_RESTART tune it. Speed (2026-12-17): GMRES
tolerance 1e-7 (was 1e-9; TRACE_FEM_TOL), ~30% fewer iterations, S the
same to 3e-8. Where the time goes (TRACE_FEM_TIME): the Whitney block's
f32 factor solve reads the whole factor each iteration (memory-bound,
about half the preconditioner), Gauss-Seidel the rest. Tried and dropped:
a multicolour parallel Gauss-Seidel (no gain, the sweeps are memory-
bound too) and longer GMRES restarts (50/100: no fewer iterations).
Solver speed (2026-12-23): 2-4x, S the same to 1.5e-7 on patch245, iris,
via, msline, rhcp, crossover, cpwg and msline from 20 MHz, patch245 with
PML. `Past` keeps the fields solved on the mesh (orthonormal, up to 300 MB)
and projects each new frequency on them (Galerkin): residual under 1e-5
(TRACE_FEM_ROM) is the answer, else GMRES starts there. `Smoother`:
Gauss-Seidel in f32 on compact blocks, blocks of one colour at once, all
right-hand sides side by side (this does gain, unlike colouring single
unknowns; blocks all at once on old values stall GMRES at 0.15). faer's
own threads lose on small work: triangular solves are one thread a column,
factors under 100M entries one thread (8x faster at 10M). GMRES's basis is
f32, its products and vectors threaded. Order 1 is iterative from 20k
unknowns (one factor for the points near it), was 150k.
`symfac.rs` (later that day; faer's sparse factor is gone): multifrontal
complex symmetric L D Lt in f32 or f64, tree-parallel. Pivot blocks'
inverses stay in f64 with every product with them: rounded to f32, GMRES
went from 4 steps to 77. Order: smallest breadth-first level that leaves
each side a third, thinned by Fiduccia-Mattheyses (`thin_separator`):
patch245 at 179k 729 -> 162 G products, 2.2 -> 0.94 GB. With that the whole
order-2 matrix in f32 beats p-multigrid up to 200k unknowns (`FULL_MAX`,
memory allowing by `FULL_BYTES`; TRACE_FEM_PRE=full|pmg forces). The PML is
two cells deep (0.3 of it, then the rest), as good as three equal ones.
Tried and dropped: PML left out of p-multigrid's factored block (residual
stays 1.0). GMRES cycles are 25 to 150 steps, by 1 GB of basis: a Vivaldi in
a PML (320k) needed 253 steps in cycles of 150 and failed after 600 of 25,
then fell to a double-precision factor and was killed for memory.
`SymFactor::new` now refuses a factor over the free memory (`NO_ROOM`), and
`sym_solve` then takes the f32 one with GMRES. Open models get no start edge
over half a wave (`no_longer`; merged grids had cells of three waves).
Antennas need unknowns, not a smarter start (2026-12-23): under 200k their
S11 is noise (PIFA 5.8 GHz -1.6 or -14 dB by the mesh's luck, -6.3 at
385k with dS falling to 0.010); judge them at 350k or more. Tried and
dropped: grading element size about the copper. Long driven outlines of 9
to 64 corners (`long_outline`: a Vivaldi's taper) get cells 1.4 slot
widths wide and nodes on the true edge (`snap_sheets`): S11 at 4.4 GHz by
pass 0.51, 0.42, 0.40 where it was 0.68, 0.66, 0.63, 0.57. For a PIFA or a
probe patch snapping gained nothing. A Vivaldi's port is
balanced, 100 ohm (`rp`; `Antenna::z_port` goes to every setup's `z_ref`),
its margin 0.15 λ: at 0.05 λ the arms beside the mouth rang and S11 peaked
every 1.1 GHz into any resistance. Now -10 dB or better from f to 2 f at
2.45 and 5.8 GHz (9 points, 200k unknowns, dS 0.07-0.08). `tune` puts the
-10 dB edge on f. Sweeps two octaves wide need a factor a point: ~6 min.
A slot's S11 dip is not its resonance (`Antenna::resonance`: line and stub
taken off by `z_feed`, then where its susceptance crosses zero): the old
1.22 length factor was fitted to a chance match at 2.75 GHz while the slot
rang at 2.32. `tune_slot` runs it under resonance where Re Z = 50 and
cancels the rest with a short stub (5.8 GHz: -6.7, -20.7, -29 dB).
`Solution::dip` interpolates the samples about the lowest; the solved points
are mostly not samples, so it used to fall back to the nearest one. Starting
sizes at 350k unknowns: slot 0.1% (2.45) and -1.6% (5.8), PIFA under 1%,
dipole -2%, monopole -1%, inset patch +0.2%.
Probe patch (2026-12-25): the +4.5% once noted here had the wrong sign. The
formula's length rang low at 2.45/4/5.8/8 GHz: Trace -6.0/-5.5/-4.8/-3.8%
(450k, dS still 0.02-0.15), openEMS -3.3% and -5.9% at 2.45 and 5.8 (1M and
0.84M cells); so `probe_patch` takes 0.95 of it (now
2.418, 3.893, 5.874), rising to 0.98 at 8 GHz, where 0.95 gave 8.48. Below 200k unknowns its dip
moves by up to 7%: do not judge it there.
`patch_proximity` (2026-12-25, `ProximityPatch`): 3.8-4.2 GHz on 5880, 1.575 +
3.175 mm, l 20.4 ov 8.3 ls 11.4 sd 6: under -10 dB 3.76-4.30 GHz, openEMS
3.75-4.31 (within 1 dB in band). At 110k unknowns its dip was 0.5 GHz off, so
the optimiser chased the mesh: use 250k or more. The stub was found by solving
it once without (ls=0) and adding the stub by circuit. Its key is `sd`: `ds=`
is `trace fem`'s convergence target.
On RO4350B (Hadi's choice, three 1.524 mm boards bonded: h1 1.524, h2 3.25 with
two 0.1 mm films): l 15.6 w 23 wf 3.1 ov 4.7 ls 8.5 ws 1.6 sd 6.3 lf 18.7, under
-10 dB 3.76-4.26 GHz, -15.0 dB worst in 3.8-4.2, 6.3 dBi (openEMS 3.74-4.24,
-14.6 dB). The films move the band down about 0.5%: design with them in. With h2
4.572, or er2=1 over 5 mm of air, the line couples too weakly without a stub.
HFSS 2024 R2 (Hadi's run, 2026-12-25, converged at dS 0.005) put that size at
3.785-4.34 GHz, 1.65% above Trace at 217k unknowns and openEMS alike (their
agreement was a shared mesh error, not proof). Trace at 570k (dS 0.006) is
0.25% below HFSS, S within 0.02: a last pass of dS 0.013 is not enough here,
use maxdof=600000 ds=0.007. Gain at 4 GHz 6.61 dBi (HFSS), 6.27 (Trace at 240k),
6.29 (openEMS). Re-centred: l 15.8 w 23.3 ov 4.8 ls 8.6 sd 6.4, 3.72-4.25 GHz,
-15.3 dB worst (fine mesh). HFSS on it: 3.745-4.28 GHz, -14.8 dB worst, as
built the same; patch +-0.1 mm and er +-0.05 all under -12 dB in band; 6.55 dBi
at 4 GHz. Trace's fine mesh is 0.7% low of it here.
SMA for it: Amphenol 132289 (dims from KiCad's STEP: pin 0.38 r on the board
4.6 long, core 0.635 r, bore 2.1 r, legs 3.74-4.76, flange 9.52 x 1.65, slot
1.73). `trace fem edge_launch h=1.524 w=3.1 g=2.1 pin_r=0.38 core_r=0.635
steps=0 zref=100`: -26 dB (half model: 100 ohm ports, so zref=100, else it
reads -7 dB). `cut=8` exposes the line (6-12 scanned). HFSS (whole model, 2026-12-26):
3.730-4.280 GHz, -13.2 dB worst in band (joined on paper: -15 to -16), six
tolerance cases -12.2 to -13.9; gain 6.1-6.9 dBi, beam tilted 20 deg.
Spare (Hadi: connector on top): `trace fem sma_via` (`viasma.rs`, Amphenol
132134-10, hole 0.6 r, ground opening 1.2 r, neck 2.3): 31 mm before the patch
HFSS 3.545-4.240, -12.6 (paper -12.7), cases -10.9 to -12.8; beam peak 32 deg
off, 3.6-5.3 dBi straight ahead. At 18 mm it fails (-7.1; paper said -14).
Through and blind holes come out alike in Trace. The 5880 size and the
starting sizes were only solved on the coarse mesh: expect them 1-2% high.

`patch_proximity_2x2` (2026-12-26, `proxarray.rs`, `ProxArray`): four of these
patches, 52 x 52 mm apart, reactive 4-to-1 combiner on the buried layer, one
edge line. Half model (`half=1`, magnetic wall at x = 0): its port reads 100 ohm
for 50 (`z_port`). `feed=0` ports at the patches, `feed=2` combiner alone.
Spacings are `px`/`py` because `dx`/`dy` are `trace fem`'s array keys.
Solved as one model, 970k unknowns: 3.629-4.295 GHz, -11.8 dB worst in 3.8-4.2,
gain 12.5/12.1/10.7 dBi at 3.8/4.0/4.2, E-plane lobe on the connector side only
6.8/5.0/3.4 dB down. HFSS on that first version (2026-12-26): without the SMA
3.665-4.320, -11.4 dB (Trace 0.6% low, S within 0.03, gain within 0.2 dB at 3.8 and 4.0, 1.2 dB low at 4.2 on 600k unknowns); with
it -9.7 dB at 4.16 (tolerances -9.3 to -10.1), so the connector counts: joined
on paper it had said -11.9. Version 2 (now the default) adds two sections to the
line down (`d4 l4 w4 d5 l5 w5`), found by circuit on HFSS's own curves and
corrected by three full solves (a section acts 0.5-1 mm further on and longer
than drawn): with the SMA -13.6 to -13.9 dB calculated; HFSS gives
3.650-4.345 GHz, -14.4 dB, worst tolerances -13.5 (patch +0.1) and -14.2
(er +0.05), gain 11.8-12.4 dBi, connector-side lobe 7.0/4.8/3.8 dB down. Lessons: under 400k unknowns the
answer is wrong (S11 -0.3 dB); a combiner solved alone and joined to the patches
on paper is off by 6 dB or more (the bar and stubs couple); what works is a
circuit model with corrections fitted to the full solves, stepped a little at a
time (5-8 solves). `yt` sets the phase between the pairs: tuning it for S11 alone
tilts the beam and raises the lobe. 57 mm apart matches better but the lobe is
2.8 dB down; at 47 mm it could not be matched.
The far field (`farfield.rs`) adds the mirror half behind a magnetic wall.

Steps in a board (2026-12-26): `flex::steps(board, outline, cutouts)` parts the
board into zones whose first or last copper/laminate layer is missing and the
rest (empty where none is); `flex::body_layers` are the layers its spans count,
`span_under` the span beneath a part. Used by the 3D view (`Stack::rows`,
`lam_of`), STEP (`row_z`, `faces`) and the Altium writer (`find_zones`,
`board_regions`, `split_lines`). A zone that only lacks inner layers is not a
step. Altium: `V9_SUBSTACKn_*`, per layer `V9_STACK_LAYERk_{stack id}CONTEXT`
(0 there, 1 left out), `BoardRegions` records (type 11, `LAYERSTACKID`),
`SPLITLINEn` and `BENDINGLINEn` in 1/10000 mil from the board's or region's
lower left corner; learnt from a real rigid-flex board, seen right in
Altium by Hadi (2026-12-26). `ProxArray::board` makes the array with `cut` as such a board.
`altium_layers.rs` (2026-12-26) writes the rest of the board record as real
files have it: sections parted by `\r|RECORD=Board`, `V9_MASTERSTACK`,
`V9_CACHE_LAYERn`, the `_V8` twins with the same ids, `LAYER1..82`,
`LAYERPAIRn` and `3DCONFIGURATION`; Hadi's Altium showed only copper before.

Connector models (2026-12-26): `connmodel.rs` writes STEP files with exact
faces (`Step::plate`, `Step::turned`, rounds in halves); `EdgeSma` is the
edge SMA, `mount` puts it on a board. STEP export takes a model's file over
entity by entity (`step_graft.rs`), facets only where that fails. Check STEP
output with gmsh (OpenCASCADE: `pip install gmsh` in a venv outside the repo;
list solids, face types, boxes, volumes). `.tracepcb` keeps `Geometry::models`
beside the board (`file.rs`, zlib + base64). Altium: `/Models/N` + `Data`,
bodies with `MODELTYPE=1`; `CHECKSUM` = sum of byte x index mod 2^32, the first byte counted once (all 2246
models of three real designs), signed in `Models/Data`, unsigned at the body,
and a part on inner copper gets `LAYER=MIDn` with that layer's
`COMPONENTPLACEMENT=1`. trace-step drops triangles outside a shell's bounds:
those must count points along the edges, not only the corners.

Dip depth is not a mesh question (2026-12-11, cloud, 15 GB): patch245
with radiation walls at maxdof=1.15M converged to dS 0.020 in 6 passes
(1.03M unknowns, 7.6 GB peak; 1.45M runs out of 15 GB) and its dip is
2.4816 GHz -20.1 dB, as at 606k (-20.5 between the samples): the gap to
HFSS (-27.5) is in the model (boundary, copper, port), not the unknowns.
`Solution::dip` now reads the dip off the sweep's interpolant.
Start mesh cap (2026-12-18): `mesh_grid`'s coarse loop grows the step past
lambda/N (`hc`) when merging lines no longer fits `max_tets`; before, a
high f in a big box ignored maxdof (489k unknowns, 10 GB). CLI benchmarks
default to their case's f_adapt and sweep.
The boundary is ruled out too (2026-12-11): the same model with 15 mm PML
(pml=15, maxdof=1.15M, 5 passes to 1.05M unknowns, dS 0.019, 8.5 GB,
101 min) dips at 2.4777 GHz -19.5 dB. Copper is ruled out without a run:
the showcase's own script (github kaanevranportfolio/pyaedt-patch-antenna-
showcase) makes ground and patch Perfect E sheets, as Trace. The port too:
`trace fem patch245 ext=15` (board and feed 15 mm longer, port de-embedded
back) at 661k unknowns dips at 2.4722 GHz -18.5 dB, Zin about 46 - j11
(HFSS 48.4 - j3.9). The capacitive offset is in the patch itself (the
inset's 1 mm slots, the open edges' fringing), not in the port.

Sheet symbols (2026-12-22): `sch_sheet.rs` is the one way to change them.
A `Drawing` holds the box, texts, entry tags and arrows apart, as read;
`sheet_symbol(i)` gathers them by place, `set_sheet_symbol` redraws and
drags the wiring, `SchSel::links` selects them; their shapes and texts are
no longer `is_graphic` / `is_free_text`. The reader draws entries with the
same `entry_art`, or the writer would not find them again. Form and tool:
schview/sheet_form.rs. Drags of a selection work from the sheet as the drag
found it (`Schematics::move_from`), not step by step.

Board text and dimensions (2026-12-22): `note.rs`. `geometry.notes` says
what a set of strokes writes; the strokes stay plain tracks. A note stands
only while every stroke `Note::strokes()` gives is on the board exactly
(`note::of`), so code that moves tracks must go through `select::move_by`
/ `rotate` (they redraw it) or the note becomes loose lines. Exporters
that hold text as text use `note::labels`. The panel's fields for tracks,
arcs, vias and notes are in `itemform.rs`.

Part labels (2026-12-22): `part_text.rs` finds a part's designator and
value among its `text` strokes by fitting the letters' shape; nothing is
stored. A label alone is a `Sel` of its tracks (component set, `text`).
Anything that renames parts must add `part_text::relabel` edits. The
Altium writers use `part_text::Shown`; `same_parts` (altium_rt) pairs a
board's parts with the original's.

Lists of edits go through `edit::apply_all`, never a loop of `apply`: runs
of track, arc and via edits take one pass. Make them in order (removals
from the back, then insertions from the front, or remove and insert at one
place) so they stay runs.

Free pads and single vias (2026-12-22): `dropping.rs` (Tool::Via, Tool::Pad;
`Dropping::place` finds the spot, `net_for` the net). A free pad is a Pad with
`component: None`, in `Sel.pads`; `Edit::InsertPad/RemovePad`; its fields are
`itemform.rs` `pad_fields`. A mounting hole is `fab.unplated` with size = hole.
`ShapeTool.pulling` is a rectangle being dragged out.

Keeping work (2026-12-22): `keep.rs` has Save (`save_board`, `board_file`;
`scene.path` stays the design file it was read from, which the Altium
export writes over), the question before edits are lost (`Leave`,
`hold_open` at the top of `App::open`) and copies of unsaved work in
`<storage>/recovery/<session>/` (a locked `lock` file means the session
lives; `TRACE_KEEP_SECS` sets the interval for tests). `take_scene` puts a
new board in (`stamp` puts the constraints and impedance settings in
`Board.constraints/impedance` before a save); use it, not `self.scene = Some(..)`. Write design files with
`trace_core::file::write_whole`.

Keepouts (2026-12-22): `LayerRef::Keepout` counts on every copper layer,
`KeepoutOn(l)` on one, `KeepoutFor(on, bits)` bars only some things (make
them with `LayerRef::keep`, read with `bars()`); ask `layer.keepout()` / `keeps_out(l)`. `keepout.rs`
lists them as shapes for `Obstacles::new` and the rule check (`Kind::Keepout`);
pours cut them with other areas. `Obstacle.own` is the gap of the board edge
and cutouts, in place of the clearance. Altium marks one with byte 2 == 2 and
says what it bars in byte 45 (track), 56 (arc), 46 (fill) or
KEEPOUTRESTRICTIONS (region). Allegro's per-keepout "vias allowed" is not read, so such vias report.

DXF import and the Line tool (2026-12-22): `trace-core/src/dxf.rs` reads text
DXF into `Drawing` (pieces as `Item::Line`/`Item::Arc`, blocks placed by
`Map`), joins pieces into rings (`rings`, 1 mil), and makes the edits
(`board_shape`, `drawn`). `trace-app/src/dxfwin.rs` is the window;
`App::open` sends any .dxf there. `linetool.rs` is `Tool::Line`; its layers
are `linetool::layers()`. `pour::touched` counts keepout lines and arcs.

Dimension kinds (2026-12-22): `trace-core/src/gauge.rs` (`Gauge`: Along(deg),
Radius, Diameter, Angle; `parts` draws them, `round_at` finds a circle under
a click); a placed one is `note::What::Gauge`. The old point-to-point stays
`What::Dim`; both draw through `select::dimension_between`. The tool's kind
is `Editing::dim_kind` (`None` is point to point).

Locking and arrays (2026-12-23): `Component.locked`; `select::unlocked` takes
locked parts out of a selection (moves, turns, flips, alignment and delete go
through it) and `App::apply_edits` refuses a `PlaceComponent` of one.
`array.rs` builds rows/columns and circles out of `select::paste`; with parts
it becomes one `Edit::Parts`, vias apart. App side in `selact.rs`: the canvas
right-click menu sets `sel_todo`, done after drawing. `App::said` shows the
last message in the status bar. `rules::filled` adds the default rules of the
kinds a board lacks; `rules::has_clearance` decides whether the status bar may
say "No DRC violations". `drc::strangers` decides which copper must keep apart:
a part's pad without a net counts against everything but its own part.

Airlines (2026-12-23): core `airlines.rs` (Prim over the pieces of
`connectivity::groups`, ends on pads, vias, track ends and pour corners); app
`airlines.rs` works them out in a thread per `generation` and draws them.
`autoroute` pass 0 (only on boards with pairs) asks `Search::quiet`: 3W from
the copper of pairs except within `NEAR_PAD` of the net's own pads.
`route::offset` leaves out runs too short for their mitres.

New documents (2026-12-23): core `newdoc` (`board`, `stackup`, `schematic`)
and `stdparts` (symbols and footprints; a test holds pins = pads and pin ends
on 100 mil); app `newdoc.rs` (windows, `Leave::New`). `Schematics::unnamed`
makes the first save ask for a file. `plan` treats a board with no parts and
nets as one that has seen no sheets. `symlib` keeps the built-in library under
the path `stdparts::NAME`, which is never stored or closed.

Part properties on a sheet (2026-12-23): `schview/part_form.rs` (`part_form`
is drawn in Properties and in the Navigator; `sheet_summary` with no part).
`SchPart` boxes run from pin to pin, so a two-pin part's has no width:
`part_at` widens it, `on_body` lets a click on the body win over its leads.

Place component (2026-12-23): `partwin.rs`; `PartWin::again` brings the next
part after a drop (`canvas.rs` sets `next`), cleared by Escape and by
`place_footprint`. `fpview::paint_footprint` draws previews through `Pen`.

Parts edited on the board (2026-12-23): core `part_edit` (`connect`, `rename`,
`set_value`), app `partform.rs` (Properties). `Edit::Netlist` carries new nets.

KiCad reader (2026-12-23): `crates/trace-kicad` reads `.kicad_pcb` (KiCad 5
to 10), `.kicad_mod`/`.pretty` and `.kicad_sym`/`.kicad_symdir`. `sexp.rs`
streams one top-level list at a time; `items.rs` turns drawings, pads and
footprints into Trace's (layers: Dwgs.User is Mechanical 2, Fab 13/14,
CrtYd 15/16); `board.rs` does zones, stack-up, models and `rules()` from
`project.rs` (`.kicad_pro`: classes only prefer, the board's own limits are
the minimums); `package.rs` gives standard packages a plain body when no
model is found. Not read: `.kicad_dru`, pad-level clearance, groups, tables.
`trace-app/src/libfiles.rs` opens libraries of every kind by
the file's ending.
3D model turns: `Body3d::model_rotation_deg[2]` (Altium's ROTZ) holds the
part's own turn, added on top and taken off on the bottom; checked on TI's
DAC39RF20EVM. `Move::model_turn` keeps it so when a part moves.

KiCad schematics (2026-12-23): `trace-kicad/src/schematic.rs`, `read_schematic`
gives a `SchFile`: one sheet per use of a file (`sub.SchDoc`, `sub_B.SchDoc`),
scope Hierarchical. Global labels and power symbols are power ports (all
join), hierarchical labels ports, `PWR_FLAG` nothing. Bus aliases are written
out in the tag's text. Hidden pins are pins with nothing drawn. `cargo run
--release -p trace-kicad --example schcheck -- X.kicad_sch` compares pin nets
with `X.kicad_pcb`; the 17 demo projects all match. The `_loose` placing calls
in core skip `connect` for readers. `hier.rs` `Buses`: a node per member of
each bus run, joined to nets by name and through sheet entries.
KiCad custom rules (2026-12-23): `trace-kicad/src/custom.rs` reads
`X.kicad_dru` beside the board. Conditions are parsed to `Ask` (terms by
side A/B), written as scopes; the last rule in the file wins, so they are
reversed and put before the project's own (priorities shifted in
`board.rs::rules`). Not followed (kept disabled, `COMMENT` says why):
`fromTo`, one-sided OR across A and B, properties without a scope term.
Named rule areas used by rules become disabled `RoomDefinition` rules (they
still name a place); they must go through `shift()`. `A.Layer == B.Layer`
means neither is a via or through-hole pad. Local clearances: footprint
level, or all pads alike -> `IsPad And (InComponent(..))`, before pours.
`rule_severities` ignore -> rule disabled. In the checks `Rules::place`
(drc_fab) gives the object's extent to rules whose scope names a room
(not cached); `once_per_barrel` merges via/TH reports over layers.

Rule check speed (2026-12-23): in `drc.rs::check` the clearance pairs are
looked at by several threads (`look`/`work`, each with its own `Seen`),
extents first, then the gap, then the rule (`Needs::of`); hits are sorted by
item before they are told. `Strips` answers "is this point in the pour" and
"how near is an edge" from 20 mil bands: use it, not `inside`, for many
points against pours. `Seen` keys hold the layer (and the place, for room
scopes).

Unrouted reports (2026-12-23): one per missing connection, from
`airlines::open_ends` (pieces with pads only), placed at the pad still to be
reached, nets with pours included.

Open nets (2026-12-23): `Net::is_open` everywhere; `has_pour` only marks a
pour without copper when the board was read, never use it to skip a net.
Pouring again in the background renumbers areas: `poll_repour` carries the
picked region or keepout over with `shape::area_place` and `nth_area`.

Copper following pads (2026-12-23): `netfollow::follow`, on a copy with
everything on one net and no areas; the schematic update has its own way.
`trace_nets` takes pads by spine and outline and vias by `rings` per layer;
too wide a shape there joins copper of other nets in `follow`.

Altium dimensions (2026-12-23): `Dimensions6` holds only what is measured;
Altium stores no lines for it. Read by `trace-altium/dims.rs` into
`What::Gauge` notes, written by `trace-export/altium_dims.rs`; over a file,
`Merge::plan_dimensions` pairs records with notes after the arcs (a radius is
of one) and before the tracks (`note::labels_but` leaves their strokes out).
`Geometry::dims_read` is false in designs kept from before: their file's
dimensions stay. An unedited save over any PcbDoc must report 0 changed,
0 added, 0 removed: check it on real boards when `altium_rt.rs` changes.

Thick lines and harnesses (2026-12-22): `sch_line.rs` reshapes buses and
signal harnesses (`drag_thick_segment` / `_corner`) and puts a changed
connector back (`set_harness`, told which entry each one was so wires
follow). Forms that hold a copy to edit (sheet symbol, harness) apply it
only when nothing has the keyboard and no button is down. `tag_form` works
on every selected tag of one kind.

Dip depth settled (2026-12-22): a converged openEMS (built from source,
grids 1.5M then 3.0M cells, edge cells 0.27 then 0.18 mm; 0.5M is too coarse, -29 to -31 dB) puts
patch245 at 2.464 then 2.480 GHz, -19.5 then -19.4 dB, coupling beta 0.82,
unloaded Q 27: Trace's 2.478-2.482 GHz, -19.5 to -20.1 dB, beta 0.84, Q 27.
HFSS's public file (2.4725 GHz, -27.5 dB, beta 0.93, Q 28; a 1.5-minute
Student Edition solve) is the odd one out by 0.06 in S11. Judge a null by
beta and Q (or |dS11|), not dB: 0.06 is -20 or -27.5 dB there, and
references tuned to a deep null in HFSS always look deeper there. Not the
cause either: a hard (PEC for other modes) port face, a second-order wall
(each about 0.01 or less). Found on the way: the sweep's Floater-Hormann
interpolation lost nulls and rippled; now AAA (`fem3d::Interp`, one
denominator for all of S, its leftover through Floater-Hormann;
INTERP_MIN 7 points a band). `interp=0` solves every point,
TRACE_FEM_DIRECT=1 the direct solver at any size.

SDR card step 8 (2026-12-12, new board and first placement, no routing):
`trace newboard`, `trace fpwizard`, `trace arrange` (`arrange.rs`, plan
commands outline/from/put/move/clear/pack/chain/hug/unclash; TRACE_ARRANGE_DEBUG=1 prints chain rows) and schedit `footprint`. The
Altium SDR board's RF area was never laid out (C311/L311 and others
stacked on one spot, 45 deg), so the plan copies everything else from it,
turns U101 to 0 deg (RF up, JESD toward the FPGA), puts the 12 RF SMAs on
the top edge and lays each channel out under its SMA in signal-path
order (`chain`). Result in
sdr-card-final trace/placement.plan, pictures/placement-v2.png,
trace-notes/05-placement.md. Land patterns for the Johanson 4400BL15A0100
baluns, MABA-007159 and CVHD-950 from Hadi's datasheets (2026-12-12);
only Y601 (DNI 6-pin VCXO option, no part number) has none.

Hadi's PC (3-4 GB free) limits solves to about 250k unknowns: small or
high-frequency antennas here, large ones through the HFSS export.

Gerber import from Allegro (2026-12-24, tried on ADI's ADM6840 kit): the
IPC-356 comments give thickness and layer names (`ipc356::Netlist::names`,
`Builder::stack_from`, equal FR-4 dielectrics assumed and warned about);
tracks wholly beside the outline take no net (`take_artwork`); drill files
align fullest first; a netlist pin on a via centre becomes a surface pad.
`pi::solve` joins layers through plated pins as well as vias.

Routing card (2026-12-24): `routecard::lines` (pure, from `Router`,
`Active`, the airline's far end `Airlines::goal`, and the constraint set),
drawn by `modes::card_at` on the side clear of track and way ahead.
`Router::take_rules` falls back on `net_width`; the typed width returns.

Alignment guides (2026-12-24): `guides::Field` (pad boxes of all parts,
made at `Moving::start`); `Moving::line_up` replaces `snap_to` in the drag:
7 px reach, the 12 nearest parts on its side, grid on the axis left free.
Off after an arrow-key nudge and with Alt.

The way ahead (2026-12-24): `ahead::Ahead::tick` runs one
`autoroute::way_on` at a time in a thread, from the tip to
`Airlines::goal`; `Router::go_on` places it. `Search::tidy` is shared with
the autorouter. Single tracks only (no pairs or buses), through vias only,
150 mil a via, no vias in the net's own pads. Like all routing it passes
through pours.

3D (2026-12-24, Hadi's wish): `Options::guess` is off, so no part is drawn
that the file has no model or body of. Keep it so.
Ctrl+click on a track or via sets `App::whole_net` and `selected`, with
nothing in `edit.sel`; Shift+click toggles the selection.
`Obstacles::with_rules` (net clearances too) is what routing uses.

Net card (2026-12-24): `netcard::card` for `App::whole_net`, made once per
net and `generation`. Planes are other nets' fills within two layers
(`routecard::Planes`); gaps under 20 mil, and round the net's own vias and
pins, are not told. Single-ended formulas, vias not in delay or resistance.

3D view, hands on (2026-12-24): `touch3d.rs` (a child module of
`view3d.rs`) holds picking (`under`: rays against `Body` triangles, then
the board's plane and the scene's 2D shapes), `steer`, `cube`, the tape and
`lit_mesh`. `App::show_3d` keeps one selection with the 2D view: `selected`,
`whole_net`, `edit.sel.parts`; `App::focus` is left for the 2D view and
followed by the 3D one (set `view3d.focus = None` to fly there again).
Pours get their walls from the polygon's rings (`Builder::pour`), never
from triangle edges: their triangles meet in T-junctions. Nothing is
picked while a rigid-flex board is folded.

3D moves and clearance (2026-12-24): `Scene::stamp` is new at every
(re)build of the scene; the 3D mesh, the net card and the clearance report
are keyed by it. `App::move_in_3d` runs the same `Moving` as the canvas;
`clear3d::meets` compares outlines and heights while dragging (an overhang
can make it say too much), `clear3d::check` decides after the drop.

2D view (2026-12-24): `trace_core::section` cuts the board along a line
(`section`) or square across the track under a point (`across`); the app's
Cut tool is `cutview.rs` (heights in the strip are not to scale, on
purpose). `mapview.rs` holds the corner map and `Glide`; setting
`app.focus` or `needs_fit` glides, a board just opened jumps (`glided`).
Pours grow pads with `round_rect` and `steps` (0.25 mil from the arc).
`names.rs` writes nets and pin numbers on copper (`Taken` keeps text off
text); `modes::faults` words the violations under the pointer;
`App::peek_layer` swaps the shown layers for one frame's drawing.
Pairs' way ahead: `autoroute::pair_way_on` runs the search for one wide track
(`PairRest`: half widths, way out, way in; own copper is an obstacle),
`Active::carried_on` lays the two tracks and vias along it (`Twist` swaps
them at a via), `Active::fits` checks them; `ahead::pair_on` picks the best.
Before and after: `sinceview.rs` diffs the prims of two `Scene`s by slot, net
name and rounded shape; the older board is kept from `take_scene`.
Return current: `trace_core::returns::Map` (planes from `drc::si::Planes`,
A* through plane cells with vias and two-pin capacitors as hops); drawn by
`returnview.rs`, worked out on a thread per scene stamp and net.
Split view: `split.rs` draws `canvas::show` twice (or with `show_3d`), the
pane worked in first; `split.idle` marks the other, which takes no input.
Groups on the move: `trace_core::group::Group` sorts the free copper on a
selection into its own (`all`) and what stretches (`ends`); `groupview.rs`
keeps it for the drag (`app.carrying`) and draws it, in 2D and for 3D.
`returnlist.rs` lists `returns::worst` of the whole board in the background.
`returnfix::Fixer` finds the vias or the capacitor spot for a `returns::Break`:
it tries spots with `stitch::Spotter` and asks `Map::way` again with them.
`aside::aside(board, edits)` finds what steps aside for a move of parts with
`push::push`; `asideview.rs` runs it beside the drag. Obstacles that place or
push copper come from `Obstacles::with_rules`: `new` knows no net's own rule.

Dip readout (2026-12-25): `Solution::resonance` gives coupling and unloaded
Q from a circle fit (Kajfez) with the feed line's turn taken so that the
circle starts on |S| = 1 (free, line and coupling trade against each other:
0.6 to 1.5 fit alike). patch245 at 417k unknowns: 0.84 as the converged
solves. `dip_words` is what the app and `trace fem` print.

Pour gaps (2026-12-25): `drc::Book` holds the clearance rules made ready
once; `PourNeeds::of` gives the gap for one object, so a pour asks the same as
the check. `Pour.kicad` is KiCad's way (joined copper stays however small,
45° spokes round circular pads); `Pour.min_width` its `min_thickness`;
`Fab.join` a pad's `zone_connect` (a relief size of 0 is the pour's). An area
under a room's rule takes the widest gap asked along its outline. `merged`
joins thousands of overlapping cuts in batches, neighbours first; shapes keep
their holes with them, or a union fills them.
Compare a refill with the file's own fill after any change here:
`cargo run --release -p trace --example refill -- X.kicad_pcb` (`NEAR=x,y,r`
prints what lies at a spot). Known differences: pours the file left unfilled
or stale, and KiCad's demo boards whose stored fill is older than the board.

- Printed filters: filter.rs (prototypes, couplings), filter_line.rs (coupled
  strips from the 2D field solver, line network), filter_copper.rs (design,
  tuning on the network, copper, 3D model). `Printed::corrected` takes
  the 3D solves so far and gives the next copper: one offset for all of them
  (space mapping; one solve alone is ambiguous). filter_rods.rs: round rods in
  a metal box (`Spec::in_a_box`, interdigital and combline cavities).
  filter_iris.rs: waveguide cavities by mode matching (0.2% from the 3D
  solver); filter_ladder.rs: LC and crystal ladders; filter_helix.rs:
  helical (handbook formulas only, never checked in 3D). filter_any.rs is
  the one door to all of them (`Ask` -> `Made`) for the CLI (filter.rs) and
  the window (filterwin.rs; `TRACE_OPEN=filter:hairpin:3.8/4.2:3`).
  2026-12-30: filter_sss.rs (suspended substrate: own 2D section solver,
  `Suspended::ends` = what 3D adds at narrow/wide joints, at the strips to
  the wall, at overlaps, and the bridges under the patches; without them both
  edges came out 23% low, with them 4-7%, then `corrected` learns them from
  the solve), filter_ltcc.rs (lumped, each part sized alone: no 3D layout),
  filter_coax.rs (ceramic blocks). `Family::Film(kind)` = printed kinds on
  alumina in gold; `Ask::own_board` gives each kind its material. Compared
  with measured Mini-Circuits parts, which are never committed.
  filter_box.rs (2026-12-27): posts in a milled box, port tuning (Y of the
  box with a port over every post, three frequencies). Learned: S between
  posts is ~1 %, so delta_s 0.0002; a capacitor (dielectric slab) near
  resonance so every cavity fills; an air twin of every metal box, or its
  faces are merged (k off 2x); dimensions on 10 um, or two mesh lines 1 um
  apart cut a port off its wire. CLI cavity.rs.
- coupler.rs: tapered asymmetric stripline coupler (Cohn's exact strips; the
  gaps fitted to flat coupling, `corrected()` from 3D). Solved as two halves
  (lines alike, opposite) from a start mesh made along the lines
  (`fem3d::grid_warped`, `Setup.start`); each sweep point is solved, since a
  curve through few points of a long line goes astray.
  `grown()`: a thick strip as a thin one (fitted to finite differences); 3D
  solves thin equivalents, boards and HFSS get the real widths. Zero-thick
  sheets in HFSS couple 0.7 dB too much and lose twice (its HFSS18 run).
  Edges need a fine mesh: a coarse one gives even and odd two speeds, which
  is all that reaches the isolated port.
  reflectless.rs: bridged-T sections of constant resistance with real chip
  parts; the copper is solved once with a port in place of each part, then
  `fitted()` finds the parts' values on that. CLI coupler.rs, window
  couplerwin.rs.
  hybrid.rs: branch-line and ring hybrids of microstrip lines, a net of nodes
  solved whole; copper with holes goes to the solver cut into `pieces()`.
  broadside.rs: the wide ones (`Made.wide`), strips over each other; their
  impedances by moments on the strips' faces, tuned as impedances first,
  sizes found after (`settle()`). The 3D model has sheets that act like the
  thick copper (`thin`), HFSS the real one. It brings its own start grid
  (`mesh()`): the solver's merges near lines and lost 4% of the copper.
  `stray`: what ends and corners add, learned from S (`learn()`), kept in the
  design; `rest` is what no stray explains, added at each frequency. The ports' lines meet the strips as narrow as those are: wide
  ones faced the other layer there and cost 7 dB of isolation. `phases()`:
  the error between ports 2 and 3, from port 1 and from port 4.
- `ads.rs` + `ads.py`: a .bat that is also Python (`python -x`), run by ADS's
  own Python. Facts from Hadi's ADS 2026: a resistor may not change with
  frequency (use Z_Port), microstrip is `MLIN2`, an open stub a line as long
  as it acts. S2P in a netlist runs there too (an amplifier: gain
  within 0.06 dB of Trace).
- `ads_head.py`: what `ads.py` and `ads_pull.py` (load pull) share, put in
  at `#HEAD#`.
- `ads_em.py` + `ads_em_job.py`: flat copper to Momentum (`ads::momentum`):
  `draw` runs in ADS's Python (de, subst, emtools), `solve` in RFPro's
  (empro), both through `multi_python`, so not from the .bat itself. Coupler at
  18 GHz loses 0.44 dB in Trace, 0.52 HFSS, 0.68 Momentum (0.55 by formula).
- `pinfield.rs` (window `pinwin.rs`, `trace fem pin_field map=se:4x3 half=1`):
  Samtec SEAM8/SEAF8 mated, sizes from the prints and STEP; LCP's permittivity
  (3.5) and the leads' width in the plastic are guesses. Its own start mesh, one
  pass, order 1 (~2 s a frequency; order 2: 509k
  unknowns, ~5 GB, a minute each; order 1 reads ~3 ohm low, 66 ps for 62.5). With
  `half` the ports on the cut are 100 ohm and hear sqrt(2) more: `seen()` puts
  that and the socket ports' sign right. 6x5 contacts say what 4x3 do. Samtec's
  own dips at 10 and 17.5 GHz are there but shallower; series inductance at the
  boards (0.6 nH an end) does not explain both signals and pairs. Nor do ground
  holes beside the pads, more air round it (6 mm) or a pair in order 2 (61.2 ps to
  59, -10.8 dB back at 10 GHz to -7.8): all tried 2026-12-30.
  HFSS (his, same model) against order 2: S21 within 0.08 dB, S11 0.9 dB, crosstalk
  0.5 dB, delay 62.1 to 62.5 ps; against order 1: S21 up to 1.1 dB off at 16.5 GHz,
  S11 6 dB off at 2.5 GHz. So the extra measured loss is not the solver's.
  `whole`: bodies to their real ends (`ENDS`), names from contact 1, for the 3D
  model and `script()`. 4x10 whole is 564k unknowns in order 1 (~2 min a
  frequency); 8x20 ran out of 14 GB here. All of S for 8x20 was put together from
  patches instead, in K (S turned by the line's own delay, then i(1-S)/(1+S)),
  not in S: added in S the many small couplings give more power out than in.
- `backplane.rs` (window `backwin.rs`, `trace fem backplane cols= first= look=CD1`):
  Samtec EBTM-4 right-angle header. Leads are `Shape::Prism`, on a start mesh
  whose lines run along them (`Way`), so the slanted sides are exact; one pass,
  as made (a model's own `start` mesh is not refined for thin driven metal). One
  column in order 2: 311k unknowns, 3.4 GB, 14 s a frequency; two 526k, 10.6 GB.
  Order 1 reads the pairs 12 ohm low. Samtec's STEP is solid inside: the ground
  leads' way was read off the windows of the outer wafer, impedance (87.7 ohm)
  and a row's 22.3 ps off the return loss in the High-Speed Board-to-Board Design
  Guide. Free choices: `w`, `d`, `er`, the lowest two rows over the board's edge.
  Whole connectors go together from single columns and pairs of columns (columns
  are shielded): a column's S = R R, a pair R exp(X) R, and the X add. Within
  -64 dB of a full solve of three up to 21 GHz, -44 dB at 28 GHz, pairs as
  two-ports; added in S instead it gives 5 % too much out. Pairs of columns
  resonate above 16 GHz: a sweep of 20 points was 3 % off at 23 GHz (`interp_max`).
- Allegro's 0x2F blocks are back-drilled vias' own padstacks: base padstack, via,
  copper layers, 0, then bytes = layers cut from the top and from the bottom
  (checked on two boards: the drill always ends just past the traces' layer).
- `underboard.rs`: the board under that header. `Field::connector` (any vias,
  entered at the top, no trace there) joined to the header's S in `joined`;
  `from=` reads a solved .sNp, `best=GHz` searches the antipad by what gets through
  (by what comes back it likes a stub's narrow notch). `against_3d` there: a port
  flat on a layer among round pads needs a straight tab, and its sides on the
  trace's own mesh lines, or it is cut off and all is sent back.
  HFSS 2024 on the same (HFSS39, one column): loss within 0.1 dB to 28 GHz, delay
  0.2 ps, crosstalk above -60 dB 2 dB rms; two columns (HFSS40) loss 0.3 dB.
- `pinfield.rs` `searay`: SEAM/SEAF at 1.27 mm (FMC+, stacks 8.5 and 10) off Samtec's
  STEP. Order 2 is needed (order 1 is dBs off); pair loses 3 dB at 15 GHz, Samtec says
  13 GHz at 7 mm.
- `zcheck` vias: `viafield` for every kind (`impedance`, `antipad_for`), `impedance_in_3d`
  (fem3d, order 1, one pass from `viafield::mesh`, ~20 s) for the `via_kinds` worst.
  `ViaSetup.barrel` and `.grounds` say what the board has. Z is root(B/C) of the chain.
  Carrier single TOP to L17: 54.7, in 3D 50.8 ohm; ADI carrier pair: HFSS 101 ohm, this 105-110. `fdtd` at its own cell reads 25, 61 and
  50 (pair with stub, 3D 89.5) ohm there: not to be trusted on long vias (test
  `against_the_grid`, ignored). One oval round a pair opens the slot between: `share` 0.86.
  Two faults of the 3D vias showed on these boards: `fem3d` left the barrel out of a start
  mesh already past its limit, and `viafield::mesh` dropped a face of 0.6 mil copper (a trace off
  the mesh, or a sheet: 57 ohm for 50).
- HFSS65 (the diplexer corrected so): S11 within 0.013 rms of the prediction, every target met but
  0.03 dB of loss at 2.4025 GHz. HFSS61 (diplexer d8) against Trace's 3D: S21, S31 and the edges within 8 MHz, S11 off by
  0.05-0.08 as a size. `mux.rs` `corrected_by_both`: `known` by the arms' solves, a little
  more by the whole's, the rest added to S (`over`); `near=0.4` is enough for HFSS65.
- HFSS62/63 (SEAM/SEAF pair, mezzanine vias) against Trace's 3D: S21 within 0.02 rms to
  10 GHz, 0.055 to 32; phase 2 deg at 10 GHz. HFSS64 (carrier vias, 21 slabs of one
  laminate) failed on Hadi's PC, reason not seen: `hfss.rs` `merged` makes one of them.
- Isolated balun as a whole in 3D (order 1, dS 0.014 at 567k unknowns, 37 min): first sizes S11 -12.2, S22 -11.7,
  S32 -18.9 dB; sizes corrected from it -15.9, -18.0, -19.1, phase 0.9 deg;
  its resistors tuned to that solve (120, 150, 820 ohm) -15.9, -17.7, -23.2 (HFSS67).
  HFSS67 (23k tetrahedra, 12 passes, dS 0.015, 3 minutes) against that prediction: S11 -15.8, outputs -15.2, isolation 22.5 dB,
  loss 1.36 for 1.44 dB; rms S11 0.042, S21 0.037, S22 0.029, S33 0.053, S32 0.009; phase between the outputs -0.6 to 2.6 deg
  for -0.9 to 0.8; S21 up to 5 deg later in Trace at 6 GHz. No "not planar" messages left. Calculated S21 is within 0.02 of 3D, S11,
  S22 and S32 only within 0.08, cause not found (no added length, C or L at the split or the pads explains it). A .s3p of
  `own()` has no port lines, a 3D one has: take `feed` and `leaving()` off before comparing phases.
- HFSS66 (two single vias TOP-L17, 100 mil apart) against Trace's 3D: 48.8 / 47.9 ohm, S21 at 10 GHz -53 / -57 deg,
  coupling -58 / -50 dB. Too coarse a mesh about the barrel makes the delay long (one via alone: -65 deg with 65k
  unknowns, -56.7 with 756k); the coupling's 8 dB is not explained.
- Isolated balun: the 7.7 deg of HFSS58 were the lines' open ends beside each other in
  one arm, beside a line in the other (`aside`). Found with the two inverters alone in
  3D (divider.rs test `inverters_in_3d`, ignored; ORDER=1 30 s an arm, 2: 7 min).
  `layers.rs` takes grounds with openings and resistors now.
- `onboard.rs`: a pair's vias read off a board (`Breakout::read`, layers counted from
  the connector), by `Field::connector` or solved alone (`model`, `fem breakout`), joined
  to a pin field's S. On a 26-layer board with 24 planes the calculation sends 2 to 7 dB
  too much back (its trace ends over the clearance are too inductive there); 3D in order
  1 refined to ~670k unknowns fits 16 GB and agrees with order 2 on a 9-layer piece.
  `trace via` (FDTD) on the same via is not settled at its own cell: the impedance goes
  68, 81, 90 ohm with cells of 2, 1.3, 0.8 mil, so use `--accurate` on long vias.
- `channel.rs`: eye (`eye.rs`, PAM4 too) and TDR of S-parameters; data goes to the
  first end. Panel `eyewin.rs` (`EyePanel`, in the connector windows and one of its
  own, `TRACE_OPEN=eye:56,pam4:FILE`); `trace channel`.
- `islands.rs`: loose pads beside a matching line. Loose capacitance, and the
  stub with 0/1/2 joined neighbours (they shield one another), from the field
  solver; `less`: line current spreads into joined copper (0.75, from 3D).
  `against_3d` (ignored; env J, W, LONG...) prints circuit and `fem3d`. Look at the
  phase of S11: its size is the same from both ends, and hid the columns being
  counted from the wrong one until HFSS showed it.
- `pindelay.rs`: `Fab::delay_ps` on pads; `connectivity::lengths` turns it into
  `Net::inside_length` (at the speed of the net's own tracks), part of
  `total_length`, so all matching sees it. `Backplane::delays` gives a leg's own.
- `viafield.rs`: vias between planes in milliseconds (`trace viadesign`,
  window `viafieldwin.rs`): plane-pair waves (Hankel functions) between all
  vias, ground vias as unknowns, static capacitance to each plane, coupling
  of the traces side by side (`Near::beside`: near vias' isolation is mostly
  this), and a fit for the last of the trace over pad and hole (numbers from
  eight vias in 3D). Against `fem3d`: S11 within 4 dB, what is heard up to
  6 dB low (3D's traces are sheets at the copper's top, so couple more).
  `mesh()` gives `fem3d::via_near` a start mesh with round barrels: without
  it their inductance came out a third low. `against_3d` (ignored) prints
  both side by side.
- `loadpull.rs`: harmonic balance of one bipolar transistor (`trace pull`,
  pullwin.rs; within 0.001 dB of ADS 2026). Everything linear is folded onto the device's four places
  (`round()`); slopes come from dual numbers `D`. ADS writes `C=0.05 pF` with
  a space: `unitless()`. `oscillates()` is Platzker's normalised determinant:
  harmonic balance alone calls an oscillating amplifier fine. No vendor's
  model may be committed; the tests' own is made up.
- `amp.rs`: amplifiers (window ampwin.rs). S is S11, S12, S21, S22.
  `Device::with()` puts a resistor in, noise by chain correlation matrices;
  `design()` matches each side by matching.rs, then tunes both at once.
  Checked against Pozar's examples and scikit-rf (0.01 dB).
- `matching.rs`: matching networks (`trace matching`; `trace match` is length
  matching). `parts` go from the load to the source. `ladders()` lists the
  orders, `best()` tunes each from spread starts, `rank()` sorts. A line's
  width takes ~1 s to find: `sizes()` off the window's thread.
  reflectless.rs: `flat` is Morgan's cell (`CELL`: order, slopes;
  `Cell`: its layout). HFSS's word for series R-L-C is "Serial".
  `Lumped.film`: a chip resistor as a local sheet, as HFSS has it.
- divider.rs: Wilkinson (even/odd halves from field solver tables, so S and
  resistor power are exact in the model) and Marchand balun (strips in a
  ground window; both outputs on ONE side: on opposite sides the return
  currents must cross the window and S21 falls to -15 dB; a slot balun was
  tried and radiates a third, in a box the box resonates in band).
  Kind::Isolated is a Wilkinson with an inverter in each arm (microstrip to
  slot and back, `Slot`): both alike but for the way the output leaves the
  slot. Crossings need an open stub on the line and a long slot past them
  (quarter waves); a via and a round slot end hold -5 dB only. The cell's
  sizes (`CELL`) are from 3D; the circuit's end corrections are fitted to
  two solves. (A bridge with a resistor between a Marchand's outputs was
  tried first: -9 dB at best in 3D.) `enough()`: unknowns for every edge.
  Whole board in 3D, 2-6 GHz (dS 0.013): S32 -19.5, S11 -11.3 (the circuit
  says -15.5; worst at 2.6 and 5.5 GHz), S22 -14.7, loss 1.4 dB.
  `setup()` hands the solver its own start mesh with every edge in it when
  85 % of the unknowns hold it: the usual start, merged to a third of them,
  left 10-12 % of the copper out, and S and the loss were wrong with it.
  `corrected()` keeps 3D minus circuit as an offset (complex, feeds taken off)
  and tunes again within a step; fitting sizes to the 3D S did not converge.
  `model()` has ribbons for vias (solver), `real()` round ones (HFSS, view).
  fem3d `torn_copper`: pieces, short ends and bridged gaps of copper a lumped
  port drives are split before the first pass; `TRACE_FEM_CONN=1` prints each
  sheet's copper area in the mesh against the model's. CLI/window divider.rs,
  dividerwin.rs.
  Coupler S41 is one delay: opposite lags alike by 0.55 ps (HFSS 1.1), from
  the bend at the close end. `Ask.teeth` (centred on the edge, so Z stays)
  slows alike: 0, 0.3, 0.5 mm deep give 10.0, 12.6, 17.8 dB (8-18 GHz).
  Not the same depth for all: on the 1-18 GHz one 0.55 mm turned +0.55 ps
  into -0.6 (8.4 dB), so none by default until it is worked out per design.
  fem3d `light()`: past FULL_MAX the symbolic factor's size and work decide
  between a whole single-precision factor and p-multigrid (kept per mesh).
  hfss.rs: `full` = a laminate fills the box: no "Region" (stripline).
  hfss.rs (2026-12-27, from two failed HFSS runs): a cut that leaves nothing
  is a null body and stops the solver; a Region cut by dozens of abutting
  solids can fail whole. A mock that only accepts calls shows neither: check
  a script's solids in a CAD kernel (OCC) for null, overlap, lost volume.
  standsma.rs: right-angle SMAs on a 4-layer board, half model, searched by
  edgelaunch::run (generic over `Launch`). Needs mesh lines beside the
  line's edges: without, the port's own mesh holds the line 6-16 % off and
  S11 has a floor of -21..-30 dB at DC (edgelaunch.rs still has ~-29). CLI sma.rs.
  Order 2 is NOT to be trusted here: the Amphenol read -21 dB at 8 GHz in
  one pass, -17 in two, dS 0.16 at the third; order 1 settles at -7 (300k
  and 600k unknowns), true round posts -5..-7. Sheets' round edges are
  staircases, so the mesh must be fine. The CLI uses order 1, 150k (a
  minute a try). Openings about 1.65-1.8 mm beat tight ones there; "open
  planes are worse" came from the order-2 mesh. Samtec sent (w1=.56 l1=2.7
  mouth=1.7 cut=1.45): order 2 -28..-31, order 1 -17.3, HFSS -16.5.
  Amphenol with full pins: best -14.5 (300k); `down=2.0` (0.5 mm tail) -22 at once.
  A script for HFSS must be written with the full `band=`: the sweep comes
  from it (one sent with 7.9:8 told nothing). HFSS scripts use BasisOrder 1.
- HFSS (order 1, 0.1-8 GHz) of the launches: Samtec -22.1 (Trace -24.0: fine),
  Amphenol short pins -17.0 (Trace -20.2, 5 dB off at 6 GHz). Hence
  `StandSma::follow` / `measured=`: S11 of HFSS less Trace's own, added.
  The correction holds on one mesh only, so no finer-mesh check then
  (`Launch::corrected`). Amphenol: 23 tries round -17 got -18.2 at best.
  Hadi 2026-12-28: "forget the SMA": no more work on the launches; Samtec
  is the finished one.
- filter_box.rs as milled: `corner` = square notches of 0.38 r in Trace's
  models (`NOTCH`, equal field energy), true fillets in HFSS (`hfss::Fillet`)
  and STEP; `hole` = wire in an air hole, then an SMA jack's coax with wave
  ports. `follow` (CLI like=ROUNDS) aims at what a box HFSS confirmed reads in
  Trace, so the mesh's own offset (screws 2.7 % high) drops out.
  `solve` lets missed metal take 80 % of the unknowns (missed_metal loop).
  filter_siw.rs: SIW, a 2D multiple-scattering solve over the vias (no z
  variation), one window at a time, then a line of guide; its 3D model has the
  via rows as a solid wall (`model(false)`), HFSS gets every via
  (`model_whole`). Copper roughness is `Ask.rough` for every kind.
  `line_loss` (ignored test): fem3d's zero-thickness copper loses about 17%
  less than the 2D solver (edge currents), 35 um copper 7% less.
  In a 3D model each island
  of copper needs its own net number, and a hole is a square post: a thin rod
  can miss the mesh and leave the strip ungrounded. Check a kind with
  `TRACE_FILTER=Hairpin,150000 cargo test -p trace-core filter_against --
  --ignored --nocapture`.
- SIW correction: `SiwFilter::corrected(runs)` fits `Known` (offsets of the
  dials, one taper echo at the guide's start, its loss) to 3D solves, then
  sets the dials again. The tapers, not the windows, spoil S11.
- hfss.rs `faces_on` picks faces of every solid meshed (`FILLED`), not only
  the air box: a missed laminate face is a PEC wall in HFSS.
- HFSS facts, measured: 50 ohm line at 4 GHz, 2D 1.49 dB/m, HFSS solid copper
  1.40, HFSS zero-thickness sheet 2.59 (one- or two-sided alike), fem3d sheet
  1.24, fem3d solid 1.38. Waveguide S must be exported with DoRenorm False.
- Printed filters in 3D are sheets: `run_of` stores the design `as_sheets()`
  (network without thickness, `lift` = how much the real copper is higher) and
  frequencies already lifted; `corrected` takes the lift out again. Solid
  copper in fem3d does not settle at 850k unknowns (dS 0.2).
- fem3d `missed_metal`: PEC solids with no tetrahedron inside; the mesh is
  refined about them, `Solution.missed` counts what stays lost.
- fem3d takes the copper loss of a model with two or more ports off all the
  waves that go out, not off S21 alone (that zeroed a filter's stop band).
- **Fields versus phase** (`fieldmap.rs`, `fem3d::plane_map`, app `fieldwin.rs`,
  `trace_export::fields`): maps are peak phasors (e^{jwt}) for 1 W into the
  whole antenna. HFSS's export at phase 90 is minus the imaginary part. The two
  models start the feed at different places: one common phase is taken out.
- **3D current** (`SheetCurrent`, `render3d::Paint::current`): flat copper shows
  z x (H over - H under) from its own map, sampled 5 um off each face; other
  copper reads H beside it on the coarse grid. `FieldGrid` and the model stay a
  half in the solver, `farfield` and exports; `Model::whole` and
  `FieldGrid::whole` are for pictures only. `Scene::stretched` scales z, so
  field lookups go through `Scene::real`.
- **Board step tool** (2026-12-26): `trace_core::step` makes a step, a rigid
  `flex::Zone` without the layers over (or under) one copper layer: `split` (a
  line cuts the outline), `clip` (a box), `strip` (along an edge), `depth`,
  `thickness`, `missing(board, layer)` (where a layer does not exist; pours and
  the 3D mask openings are cut by it) and `lost_copper` (the rule check's
  `Kind::MissingLayer`). `steptool.rs` is the tool and its card, which also
  shows in 3D; edits are `Edit::Flex`, which now pours again where zones
  changed. Screenshots: `TRACE_OPEN=step` or `step:right,300,1,3d`.
- **Stack-up in the board's 3D view** (`stack3d.rs`, a child of `view3d.rs`):
  `Options::{layers, tall, gap}`; `stack()` takes the options and every height
  comes from it, so what reads a height for the user goes through
  `Stack::real`. `TRACE_OPEN=3d:layers,tall=3,gap=6` for screenshots.

## RF circuits

`trace_core::circuit` solves a circuit of any shape by nodes (Y), and gives S at its ports; `rfcktwin.rs`
draws it, `trace circuit` runs its text (`.tracerf`, one line a part). The drawing is the truth where parts
have places: `join()` names the nodes from pins, wires and labels. Strips come from `field.rs` through
`Laminate`, a kept table: a single strip's is filled once, coupled ones only where they are asked for (a
second each). Checked against ngspice and, by `ads::circuit` (`ads_circuit.py`), against ADS. While the
pointer is on the sheet it holds the keyboard focus, so that Delete and undo do not reach a board behind.

## Log-periodic antennas

`lpda.rs` (CLI lpda.rs, window lpdawin.rs, `TRACE_OPEN=lpda:2/5`): Carrel's sizes, then the feed line and the
tail behind the longest dipole searched together. Dipoles by moments (thin wires, `helped()` for the board's
loading), the feed two half-height microstrips. `mesh()` is its own start mesh, every strip's edge a line, sizes
on the micrometre, or the solver drops faces a hair outside (it lost 20 %). Gain dips a dB or two at single
frequencies in both calculations: a mode held between dipoles. `reflectless.rs` test `bodies_lie_apart`: pads
apart is not enough, bodies are longer. `filter_sss.rs` `each()`: subtract what a solve teaches from the design
whose own response is the wanted one, never from the copper solved.

HFSS on the filters (2026-12-31): reflectionless of real parts as `fit` said (S11 -15.8 dB at worst, 0.1-3 GHz; pass
band loss 0.38); suspended v3 1.667-4.364 GHz, -11.5; thin film 2.979-3.654, -8.9 (the design's -16). The next round is
`measured=HFSS.s2p built=<every size of the copper sent>`: without `built` the file is taken for the first design's.
A suspended filter is not the same from both ends, a printed one is.

**Why the suspended filter stayed at -11 dB (2027-01-02):** each strip to the wall ends on a 2 mm tab of ground that
runs the rest of the way: a shorter strip is a longer tab, so its inductance falls half as fast as `high_pass` said, and
every correction overshot elsewhere. With the tab as a line, one set of `ENDS` fits HFSS50/53/57 to 0.041 (0.073 before,
and 2.1 mm of made-up strip). What is left is not looked into (coupling between neighbours?). The new design (1.77-4.3, 13 and 11, housing 12 x 3, `rounds=3`): 3D -16 at the very edges, -20 inside, after
one correction; a finer mesh (430k for 338k) agrees. Mesh, HFSS57's copper, 350k
unknowns, rms of |S11| at 11 points against HFSS: old start 0.18, `layered` with a rim 0.11, without one 0.26-0.30: the
band sits low till edges are resolved. Check a design routine's model by HFSS of copper that is NOT the design's.

## Multiplexers

**In metal channels** (`muxmetal.rs`; `trace muxmetal dir=DIR` tunes, solves each part in 3D and corrects, going on from what DIR holds; no window yet; `designs/mux3` is such a DIR); `learn` first fits a few values for all strips of a section (`Suspended::ends`, and `near`: what a high-pass's neighbours do past each other, the coupling of its strips to the walls above all), then small lengths: with lengths alone short crowded filters stay 0.1-0.3 off in S and the rounds do not converge. Overlaps or stubs under 0.3 mm mean the strips are too wide (`Step::strip`); `housing()` is all of it in one model. Solve strips in air with `Model::thick(filter_sss::THICK)`, scripts get the sheets and `Options.copper`: thin sheets put a suspended filter's edges 2-3 % low against HFSS70, thick ones within 1 %: suspended stripline, at each step
between bands a low-pass and a high-pass of `filter_sss.rs`, the lower bands split again behind the low-pass, all lengths
tuned together. Three bands (DC-1.9, 2.1-3.8, 4.2-7.6; a low-pass at 7.85 in front), orders 11 | 15,13 | 17,13, thin 0.15,
channels 9 x 3 and 14 x 4: -18 dB, 1.7/1.7/1.3 dB, 55 dB, in 70 s. `tune` must look between its points: 80 a band
said "all met" with 3 dB peaks between them; it adds the peaks it finds. `junction()` is a step's T of channels; its 3D
S (`tees`) goes in the network. Their arms are long at 7.6 GHz: with 9 mm channels (8 mm from centre to filter) no tune
met the goals, with the low-passes' narrowed to 6.5/7.5/11 three starts of four do (b = 3; 4 mm high tuned worse). Tune
with points for junctions first, then bring the real ones in by steps. Lines microns apart (two arms' widths) blow a
`layered` mesh up: draw them one. `learn` takes each section's 3D S, `by_parts` joins them.

`mux.rs` (CLI mux.rs, window muxwin.rs, `TRACE_OPEN=mux:0/1.9,2.4/4`): arms on one junction, all ports by chain
matrices. A band from DC: open stubs; any other: three coupled strips first (open down to DC), then stubs to
ground. `settle` adds the peaks of a fine sweep to its grid: narrow resonances hid between the points. 3D: each
arm alone (`solve_arms`, `joined`) on no fewer than `enough` unknowns; the upper band on 280 k looked shut, on
610 k it passed. A band's correction is learnt from its own solve,
at solved points only (`points`; no interpolation at a steep edge); compare with `as_sheets`, not the plain copper. The design is not confirmed by HFSS yet.

Worst case (`Made::search`, `press`, `share`): every demand as a share of its
`Limits`, pressed by a rising p-norm through `descend`; `Corner`s are the drawn
sizes, then ±er × ±etch. Random starts come first, the best four go through all
corners. No `etch`/`er`: about 35 s for 8 starts.

3D gradients (`Setup::slopes`, `fem3d::node_slopes`): S is symmetric, so the
solved fields are their own adjoints; dS per metre of every mesh node comes from
one integral over the elements. Lumped ports only, no PML, no copper loss in
it, and the ports' faces must move rigidly. `Made::motion` turns a dimension into a motion of the
nodes: copper edges, vias, ports and box walls go as the plan does, the rest
smoothly (`Net::smooth`). `mux::by_dial` sums them; `learn` fits them beside S
(weight `MOVE`). Kept as `NAME_ROUND_BAND.slopes`. Test
`the_solver_knows_where_each_dimension_goes` (ignored, 35 s) compares with the
mesh really moved: equal to four digits. The copper's outline is rounded to a
nanometre (`divider::outlines`), coarser than the solver's tolerance, so a moved
mesh needs its outline moved with it, not remade.

## Quad-ridged horns

**Mouth and spike (2027-01-01):** in 3D, 0.3-1 GHz, a 660 mm mouth on a 510 mm horn is best (worst VSWR 2.07, 507 mm: 4.28); longer horns are worse at the very bottom. Narrow spikes come from the cavity: 660/510 with a 146.8 mm, 93.2 mm deep one has VSWR 3.3 at 1.72 GHz, 1.635 when 10 mm deeper or 13 mm wider, unmoved by mouth or length. `foam=` puts absorber on its back wall. Never two solves together near the memory's limit: the direct factor then falls back to the iteration that had just failed.

**False spikes and ripple (2027-01-02):** before blaming a horn (or anything with a start mesh of its own), look at
the field: largest away from the feed in open air = the mesh. Cells drawn out from fine lines had a median quality of
0.02 (1 is regular): local false fields, 600 times their neighbours', and an echo of 0.09 from the mouth. An echo shows
in the Fourier transform of S11 over f; HFSS60 had none there. `tidy.rs` (`tidy(model, mesh, size, keep)`): merges, moves
and swaps with each region's volume kept; `TRACE_FEM_MESH=1` prints the qualities. Use it on every extruded start.
dS between passes 0.43 -> 0.03. And check a sweep's spike by solving that very frequency: the curve between solved
points can invent it. 660/510 mm, 5 mm ridges, tip 1.8, gap 2.69, throat 147.9, depth 118, rate 6.949, foam 20,
coax, `feed=1.605`: worst VSWR 2.02 at 0.3-1 GHz, 1.39 at 0.95-2.3, 1.68 at 2.2-6 (the runs join within 0.06 in S11). **Give `feed=` with the other
dials:** left out, it is chosen for the band asked, so `lo=0.95` and `lo=2.2` solved pins at 7.3 and 3.5 mm: three horns,
not one (their 1.49 and 1.81 are not this horn's). Compare the "Pins" line of every run and script.

HFSS scripts: `sharp` setups ask for a mesh length in all FILLED solids, the air too; not above `MESH_MOST` cells
(HFSS55 hung on 10 M). A quarter model to 6 GHz is still 0.5 M at a third of a wavelength.
`horn top=2 hfss=` is the light one (HFSS59); models over the cap refine 20 % a pass from 3 passes on.
HFSS59 (2026-12-31, 0.27-2 GHz, 10k tetrahedra, dS 0.02): S11 within 0.018 rms and 0.036 at most of `horn solve=`,
worst VSWR over 0.335 GHz 2.55 for 2.53. For the upper part give `lo=2` with every size: the air shrinks with it (HFSS60).
Never build beside a 1.2 M solve: it peaks at 12.9 GB and the group is stopped at about 14.
`qrhorn.rs` (CLI horn.rs, window hornwin.rs, `TRACE_OPEN=horn:0.3/6`). Quick answer: the lowest TE mode of each
cross-section (2D elements; the voltage from the nodes' own reaction, not from the field beside them), the flare
as a line, the cavity by its empty guide's modes. Overlap those with H along the horn, not with E: the cells' own
small error in E shorts the ridges. `LOST`, `PIN`, `MOUTH` are fitted to 3D on one horn (test `fit`, a file of GHz
dB degrees); within 0.18 rms of S11, and a second horn (0.3-6 GHz, default sizes) came out alike;
at the very bottom 3D is worse (-3.8 dB at 0.3 GHz for -7.4), so the mouth wants a tenth more than half a wave. The pin's own inductance (0.2 nH a mm times ln 4 gap/tip) sets the match at the
top of the band: thin tips, small gaps. `mesh()`: the cross-section's triangles drawn out along the horn, all
of the metal exact; a quarter for S11, a half for the gain, each part of the band with its own air and mesh.
`Shape::Loft`: outlines with the same number of corners at rising places along an axis, straight between them;
for convex outlines only in render3d.
Sweeps: a horn's single-precision factor fails even at its own frequency; `own` and `sure` in `fem3d::solve` then
give every later point its own factor, or a double-precision one, instead of two times 300 lost steps.
HFSS60 (2-6 GHz, 54k tetrahedra, dS 0.006): rms 0.053 against Trace's 28 points, worst 0.168 at 3.18 GHz. The spike at
2.60 GHz is a real narrow resonance: fine steps in Trace (300k unknowns, 81 points) show it at 2.600 too (-5.8 dB); at
3.0-3.2 GHz the two still differ (Trace -7.8 at 3.02, -8.6 at 3.14; HFSS -7.4 at 3.19). Coarse sweeps miss such lines.
`layers.rs` `Model::layered`: start mesh for flat copper with straight walls and lumped ports (`Setup.start`): spade's
constrained Delaunay triangles in the plane, prisms through the layers. `every_edge`'s tensor grid moved S of the mux's
upper arm by up to 0.27 between 1.0M and 1.2M unknowns. Both were WRONG beside a 0.15 mm gap: without a thin row of
triangles along each copper edge (`Fine.rim`, 0.2 of the local size) S of a coupled section is off by 0.15-0.3 however
fine the rest is; with 0.1, 0.2 or 0.3 it agrees within 0.05 (`debug_edges_settle`). So diplexer corrections learnt
before 2026-12-31 chased the mesh, and dS between passes did not show it.
The rim alone is not enough (2027-01-01): `layered` let all other sizes grow 13 to 240 times to meet a count, and a 0.2 mm
line counted 15-30 % low in Z0. Now rim 0.33 and sizes at most `COARSE` = 2 times: each copper edge then counts 15-20 um
further out (at 0.5 mm over ground) for every strip and gap, what 35 um of copper does too, so `as_solver` sets the
calculation at t = 0.065 h. An adaptive pass would undo that at some edges only, so arms are solved on one pass. Check a piece by
itself first (`debug_pieces`, ONLY="thin line", half a minute) before blaming a design. What is left there is the corner
and the tees, for `learn`. `solve_arms` tells `done` after every point; the CLI goes on from NAME_ROUND_BAND files.
`Made.rest`: what the last solve of each arm is beyond its learnt calculation (S11, S22 added, S12/S21 as a share), smooth over
frequency once the mesh is right, carried into every later calculation by `Ready::s`. It foresaw the next solve's worst return loss
within 0.5 dB. `Made::joined` is the verdict without any calculation: the solved arms themselves, at their own points.
Arms solved alone and joined are within 0.03 of the junction solved whole (`the_junction_is_the_sum_of_its_arms`).
`Made.near` / `near=PERCENT`: a trust region about the last solved sizes.
