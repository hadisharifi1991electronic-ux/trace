
- **LTspice schematic export.** `trace spice <sheets> out.asc ...` and the
  SPICE window's Write deck… (LTspice schematic type) write an `.asc`
  that opens in LTspice: R, C, L, D, Q, M and sources as LTspice's own
  symbols joined by net labels, everything else (regulator subcircuits,
  switches, controlled sources) and the analysis and model lines as
  SPICE directives on the sheet.
- **Part temperatures and resistor ratings from SPICE losses.** Each
  part's temperature is ambient plus its loss times its thermal
  resistance: given per part (`D1 Q1=60` K/W in the window, `--rth`) or,
  for diodes and transistors, a typical figure for their footprint (SMA
  100, SMB 75, SOT-23 300, DPAK 50, PowerPAK SO-8 50 K/W; little copper,
  so real boards run cooler). Chip resistors over half their size's
  rating (0402 1/16 W ... 2512 1 W) are listed. Ambient in the window or
  `--power ambient=40`.
- **SPICE tolerances: Monte Carlo and worst case.** Give parts a
  tolerance (`R1 R2=1%`, `C1 L1=20%`, a source's DC `V2=2%`) in the SPICE
  window's Corners and tolerances section or with `trace spice ... --tol
  "R1 R2=1%" --mc 100` (uniform; `100:gauss` puts the tolerance at 3σ) or
  `--wc` (every extreme, up to 8 parts): each measurement's min, mean,
  max and σ, and the values where its extremes fell. Closed-loop buck,
  divider 1%, reference 2%, C and L 20%: Vout 3.189-3.413 V worst case,
  ripple 69-109 mV.
- **SPICE corners.** List values for any parts (`V1=DC 9,DC 12,DC 16`,
  `R5=1.1,3.3`) in the SPICE window's Corners section or with
  `trace spice ... --sweep V1=DC 9,DC 16 --sweep R5=1.1,3.3`: every
  combination is run and shown as one table of Vout, ripple, start-up
  overshoot, efficiency, load step and, with the frequency response,
  crossover and phase margin (CSV too). A closed-loop buck over 9-16 V:
  phase margin 41-48°, efficiency 88.7-93.0%. A `SPICE:` line's `{V}`
  is the part's value.
- **Loop gain from SPICE: Bode plot, crossover, phase and gain margin.**
  Break the loop at a pin (the feedback divider's top) in the SPICE
  window or with `trace spice ... --loop R5:1`: an AC sweep gives the loop
  gain (Middlebrook injection) for linear circuits and averaged models;
  for switching regulators, the frequency response measures it with small
  sines injected in transient runs (`--fra R5:1:1k:100k:10`). A
  closed-loop 200 kHz buck in ngspice: crossover 18.9 kHz, phase margin
  45°. Runs that stop early (no convergence) are now reported.
- Power measurements list the losses by part (diodes, MOSFETs, inductor
  DCR, capacitor ESR, resistors; the loads left out).
- **LTspice, and power measurements from SPICE runs.** The SPICE window
  (and `trace spice`) runs the sheets in ngspice or LTspice (found in its
  install folder, the PATH or TRACE_LTSPICE; its binary raw files and
  `.meas` results read back). Power parts: C and L parasitics after the
  value (`22uF Rser=5m Lser=1n`, `4.7uH DCR=20m`), Q (pins C, B, E) and M
  (D, G, S: LTspice's own Si4410DY and the like) with the model as the
  value, model files (`.lib`, an LT regulator's `.sub`) and extra lines
  (`.meas`, `.param`). Transient runs take a save-from time, a largest
  step and LTspice's start-up. A transient run's measurements: Vout and
  its ripple (p-p, RMS), start-up (10-90% rise, time to 90%, overshoot,
  settling), switching frequency, duty, edges and period jitter (RMS,
  p-p, cycle to cycle) on the switch node, input and output power and
  efficiency, the inductor's average, ripple and peak current, and a
  load step (a current source the window adds) with its undershoot,
  overshoot and recovery; each shown trace's average, p-p, RMS,
  frequency and jitter too. CLI: `--sim ltspice --lib FILE --startup
  --load-step OUT:I1:I2:AT --power out=OUT,in=V1,load=R1,sw=SW,l=L1`.
- Sheets of parts joined by net labels alone (no wires) are kept when
  saved as a Trace schematic (they were saved empty).
- **PIFA starts 0.057 λ high** (7 mm at 2.45 GHz, was 0.03 λ): at 3.7 mm
  the input read about 12 ohm and the dip stayed near -4 dB wherever the
  feed sat. At 7 mm the 2.45 GHz PIFA tunes in 3 solves to 2.450 GHz,
  S11 -27.6 dB, -10 dB from 2.33 to 2.61 GHz (FEM, 222k unknowns).
- **Polar cuts from the CLI** (`ff_svg=out.svg` with `farfield=`): the
  phi 0 and 90 planes' gain as two polar plots, with the beamwidths.
- **3D FEM unknowns from the free memory**: the Antenna and 3D model
  windows start at as many unknowns as 85% of the memory free when Trace
  starts can hold (about 6.5 kB each at the peak), 150k-650k: about 390k
  with 3 GB free, up from a fixed 350k and 200k.
- **PML in the exports**: an openEMS export of a model with PML walls (the
  antennas' default) ends its grid where Trace's air ends and puts
  openEMS's 8 PML cells outside it; before, they sat inside the box and
  took almost all of the antenna's air. Open faces of other models with
  nothing touching them get the same. HFSS keeps a radiation boundary on
  the box face, with the PML's space as air (noted in the export).
- **SPICE from the sheet** (schematic: SPICE… button, Active Bar's
  Validate menu; `trace spice <sheets> <out.cir> op|tran STEP STOP|ac N
  START STOP [--run]`): the open sheets' R, C, L, diodes and V/I sources
  as a SPICE deck (values such as 4k7, 1R5, 100nF read; GND nets are node
  0; a part whose description starts `SPICE:` gives its own line; DNI parts
  and anything else are listed as skipped). With ngspice installed (PATH,
  `C:\Spice64\bin`, or TRACE_NGSPICE) Trace runs it and plots the result:
  node voltages for an operating point, waveforms for a transient, dB on a
  log axis for an AC sweep.
- **Parameter Manager** (schematic: Parameters… button, Active Bar's
  Validate menu): every part on the open sheets in one table (sheet,
  designator, library part, value, footprint, description), filtered by
  text; edit cells in place or find and replace down a column (part of
  the text or the whole text); changes show in orange until Apply writes
  them as one undo step. Update PCB then takes values and footprints to
  the board.
- **Sheet templates** (schematic: Template… button, Active Bar's Validate
  menu): paper (A4-A2, A-D, or each sheet's own; never smaller than what
  is drawn), a border with zone numbers and letters, and the title block
  fields (project, number, rev, drawn by, engineer, date, company; the
  sheet title, file, size and "Sheet n of N" filled in per sheet), put on
  this sheet or every open sheet as one undo step, saved to and read from
  a .tracetpl file. Applying again replaces the last template's border
  marks and title block; parts and wires never move.

