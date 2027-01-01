
- Impedance check: every kind of via on a board, single or of a pair, in a minute or two
  (380 kinds on two 17 and 24 layer boards) instead of minutes for each; the worst also in
  3D when asked for, in some 20 seconds each, with the finite-element solver (the time-domain
  one read 50 ohm for a 90 ohm pair through 24 layers). Each says what it sends back and the antipad that brings it to the
  target. Vias are read as they are: backdrilled and blind ones without the stub they do not
  have, the clearance from the layers the barrel reaches, the ground vias where they stand.
- A via's impedance is that of the line with the same reflection and delay. It was read from
  the reflection alone, which put a 119 ohm pair (HFSS) at 138.
- Splitters and baluns: the resistors can be tuned to what a 3D solve found ("Tune the
  resistors to it", or `resistors=tune`), without solving again; `full=FILE.sNp` keeps what it
  found with each resistor a port.
- The balun with isolated outputs is checked in 3D as a whole board with first-order elements,
  which settle within 16 GB; correcting it tunes its resistors too. HFSS confirms one so made, 2-6 GHz: ports -15.2 dB at
  worst, 22.5 dB between the outputs, 1.4 dB lost, 2.6 degrees off 180.
- HFSS scripts: no more "face is not planar" messages for round walls.
- The balun with isolated outputs is tuned as a whole, its inverters as their 3D solves
  behave: about -19 dB at every port and 1.1 dB lost over 2-6 GHz, by calculation.
- 3D: a via of a board with many layers no longer loses its barrel when few unknowns are
  allowed (it was left out with a warning, and nothing got through).
- 3D vias on copper thinner than about 0.8 mil: the trace no longer comes off the mesh.
- HFSS scripts: a pair's port line runs from copper to copper, not inside it.
- HFSS scripts no longer fill the message window with errors about round faces.
- **A connector on your own boards.** `trace fem pin_field from=CONNECTOR.sNp
  seam=BOARD:PART:P,N seaf=BOARD:PART:P,N` reads a pair's way into each board off the
  layout (vias, back-drills, clearances, planes, ground vias, the layer the traces leave
  on) and joins it to the connector's S-parameters: return loss, loss, delay and, with
  `eye=Gb/s`, the eye from trace to trace. `trace fem breakout on=BOARD:PART:P,N` solves
  those vias alone in 3D or writes them for HFSS; `seam3d=` and `seaf3d=` take the result,
  Trace's or HFSS's, and `html=` shows the connector on both boards.
- Diplexers: `kept=` and `measured=` together correct a design by Trace's own 3D solves and
  by HFSS's result (or a measurement) of the whole board. HFSS on the DC-1.9 / 2.4-4 GHz one:
  isolation 41 dB and loss within 0.1 dB of Trace; the upper band's reflection -13.8 dB
  (Trace -16.7), which this correction is for.
- Checked in HFSS on a 1.27 mm pair between two real boards: 3 dB of loss at 12.7 GHz
  (Trace 12.5), 10 dB sent back at 10.4 GHz in both, the eye within 1 %.
- HFSS scripts: layers of one laminate are written as one block, which takes far fewer
  cuts on a board of many layers; a script that solves also writes all that HFSS said to
  `<name>_messages.txt`; `hfss=` names the results after the script.
- Balun with isolated outputs: the open ends of its lines now lie apart alike in both
  arms, which takes the phase error between the outputs from 6 to under 1 degree in 3D.
- Samtec SEAM and SEAF (1.27 mm, as on FMC+ cards) as a connector model:
  `trace fem pin_field pitch=1.27`, 8.5 or 10 mm board to board.
- **Allegro boards: back-drilled vias are read.** They were left out, with every
  high-speed net that uses them; now they come in with the layers drilled away. The
  file does not give the drill's size: 8 mil over the hole is taken.
- Allegro boards: the stack-up (thickness, permittivity, loss) is now read also
  where the file keeps it only in its constraints or in the drawn cross-section
  chart, and the differential pairs are read, through series capacitors too.
  Where the chart names only the laminate, its maker's 10 GHz values are used.

- Microstrip diplexers and triplexers (Design > Diplexer and triplexer…; `trace mux`): one common port and a filter for each band, tuned together; response, isolation and delay, a 3D check of each band's filter that corrects the sizes, board, Touchstone and HFSS script. HFSS confirms a diplexer (DC-1.9 and 2.4-4 GHz) within 0.013 of the 3D prediction; triplexers are not checked yet.
- Diplexers: a search for the best worst case (`trace mux … best=16`, and in the window). Set the limits (return loss, loss per band, isolation); many starts are pressed where they are worst, and it says how much of each limit is used. With `etch=` and `spread=` the limits are held at every corner of etching and permittivity too.
- 3D solver: gradients. One solve now also tells how S moves with every dimension at once, at the cost of a fraction of a solve, and the diplexer's correction learns from them.
- 3D checks of diplexers start from triangles laid along the copper instead of a grid across the whole board: with a thin row of them along every edge, where the field is steepest. Without it a narrow gap came out as another one, whatever else was refined. `near=5` keeps a correction within about 5 % of the sizes last solved, where what was learnt still holds.
- 3D checks of flat copper are more accurate: the triangles beside an edge are no longer let grow to meet the size asked for, only to twice their due. Before, a 0.2 mm line could count as up to a third lower in impedance on the starting mesh, and a diplexer was corrected towards that.
- The diplexer's 3D check is set beside copper of its real thickness, solves each band on one mesh, keeps every frequency as soon as it is solved, and a stopped one goes on where it was (`keep=`).
- A diplexer's correction carries along what the calculation cannot explain of the last solve, so the next design is foreseen within about 0.5 dB of return loss; and the solved bands are joined directly, point by point, as the final word.
- `trace mux … kept=ROUND1,ROUND2` prints how well the earlier solves foresaw the last one.
- Diplexers: group delay and how far the phase is from a straight line, for each band, calculated and as the 3D check shows it.
- 3D solver: when a finer pass does not fit in memory it goes on with the last mesh that did, in place of losing the solve.
- HFSS scripts of large models no longer hang in the mesher: the fine start mesh meant for filters was asked for in all of the air (ten million tetrahedra for the quad-ridged horn). Models too big for it now start from HFSS's own. The horn's script takes `top=` GHz, for the lower part of the band on a much smaller mesh. HFSS confirms the horn from 0.3 to 2 GHz: VSWR 2.55 at worst from 0.335 GHz up, where Trace said 2.53.
- 3D solver: when memory is short and it falls back to single precision, low frequencies and fine lines solve too; it keeps to a container's memory limit, a long sweep no longer uses more memory point after point, gives freed memory back before it refuses a solve, and one point of a sweep that will not solve no longer costs the others.
- Filters: `built=` says which copper a measurement is of, where that was itself a corrected one, so corrections can go on round after round (`trace filter`); it also prints how well the corrected calculation explains the file.

