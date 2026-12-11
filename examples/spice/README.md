# SPICE example: a closed-loop 200 kHz buck

`buck_closed_loop.tracesch`: 12 V to 3.3 V voltage-mode buck (ideal switch,
Schottky diode, 22 uH, 100 uF with 150 mOhm ESR, a gm error amplifier with
a type-II compensator, 1 A load). `buck_models.lib`: the switch and diode
models it needs.

In Trace: open the sheet, SPICE…, Transient, Step 20n, Stop 3m, Max step
20n; Models and extra lines > Add… `buck_models.lib`; Run. Expected in
ngspice: Vout 3.300 V, ripple about 86 mV p-p, 200 kHz, efficiency 92%.
Loop gain: break at R1 pin 1, From 2k to 80k, 9 points, settle 1.5m:
crossover about 19 kHz, phase margin about 45 degrees.
