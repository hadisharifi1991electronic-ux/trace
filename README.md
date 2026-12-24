# Trace

An open-source schematic and PCB design tool, in the spirit of KiCad, aimed at
Allegro-class high-speed design: one constraint manager that the router,
checker and simulator all read.

> Status: phase 1, board viewer. Trace opens Altium `.PcbDoc` and Cadence
> Allegro `.brd` boards in a desktop app, measures distances and checks
> routing and differential pairs. It also rebuilds a board from Gerber and
> drill files or an ODB++ job. Editing is paused.

## Desktop app

`trace-app` (or `trace-app.exe` on Windows) opens a window where you can:

- open any Altium `.PcbDoc` (binary or ASCII) or Allegro `.brd` from File → Open, the recent
  list, or by dropping it on the window
- read the schematic (the Schematic button, or S): open an Altium `.PrjPcb`
  for all its sheets and its board, or a single `.SchDoc`. Opening a board
  also brings in its project's schematic. Click a wire or pin to select its
  net on the board too; on the board, "Show in schematic" jumps to the sheet
  with the selected net, and the sheet list marks every sheet that has it.
  Double-click a sheet symbol to open its sheet, a sheet entry to go to its
  port on the sheet below, a port to go up to its sheet entry; the sheet
  list shows the sheet tree (⬆ goes up), and "Nets join" sets how nets
  join across sheets (Altium's net identifier scope, read from the
  project: flat, hierarchical, strict hierarchical or global). A sheet
  placed by several sheet symbols, or by a Repeat(CH,1,4) one, is a
  multi-channel sheet: each copy's parts are named R1_CH1, R1_CH2 and so on
- edit the schematic: drag parts (their wires follow, or tick "Move
  breaks wires" for Altium's Move; Ctrl at the start of a drag does the
  other one), drag a wire by a segment or corner (its ends stay put),
  Space turns, X / Y
  mirror, Delete removes; drag on the empty sheet for a selection box
  (left to right: inside, right to left: touching), Shift or Ctrl+click
  to add, Ctrl+A for all, and drag, turn, mirror or delete the selection
  as one; Ctrl+C / Ctrl+X / Ctrl+V copy, cut and paste (on any sheet,
  with new designators), Ctrl+D duplicates; right or middle drag pans.
  W draws wires (click the corners, end on a pin or wire; junctions come
  and go by themselves), N places net labels, G places power ports (GND,
  +3V3... in Altium's symbol styles), and the No ERC tool marks pins left
  open on purpose; B draws buses, Bus entry places 45 degree entries and
  Break out lays out an entry, wire and label per member of D[0..7];
  Harness places harness connectors (type and entries), Signal harness
  joins them to ports, sheet entries or other connectors, and Port places
  ports; bus members join across sheets through a D[0..7] port, harness
  members as SPI1.MOSI through a harness port; change a part's designator or value in the side
  panel; Ctrl+Z / Ctrl+Y undo and redo. Save (Ctrl+S) writes a Trace
  schematic (`.tracesch`) next to the project, which opening the
  `.PrjPcb` picks up again. Save as Altium… writes every sheet back as an
  Altium `.SchDoc` (with a copy of the `.PrjPcb` that lists them) into a
  folder you pick: what did not change is kept exactly as Altium wrote it,
  hidden parameters, footprint models and all. Update PCB… lists what the edits change on the
  board (pins moving between nets, renamed nets and parts, tracks and
  vias following their pads to a new net, parts added and removed) and
  carries them over in one undoable step; pours are poured again
- check design rules as Altium does: Tools → Design Rule Check… opens the
  Design Rule Checker (each rule kind on or off for Online DRC and for a
  batch run, stop after N violations, default 500, an HTML Design Rule
  Verification Report), Tools → Rules and Violations (D) the panel under
  the board (rule classes, the rules of a class, their violations; a click
  zooms there), Tools → Reset Error Markers. On the board the objects in
  violation are overlaid in green, with a ring at the gap and what was
  found against what the rule asks
- see clearances while moving a part, as in Altium: the part's
  ComponentClearance zone (green, red when another part is too close,
  with the gap against the rule) and each pad's copper clearance (red
  with the copper of another net that comes inside it)
- the PCB view works as Allegro does by default (View → Allegro look turns it
  off; the schematic side stays as Altium's, and every Altium tool and key
  still works on the board): Options (the active command's layer, width,
  clearance, corners, obstacles, via), Find and Visibility (etch and pins
  per layer, vias, pours, silk, DRC markers) panels on the right; the board drawn flat
  in solid colours on black with grid dots, Allegro's function keys (F2
  fit, F10 grid, F11/F12 zoom, F6 done, F9 cancel), Done/Oops/Cancel on
  the right-click menu while routing, a Find panel that sets what a click
  picks (comps, pins, vias, clines, shapes) and a command line under the
  board (`x 100 200` picks a point as a click, `ix`/`iy`/`ixy` relative,
  `zoom fit|in|out|center X Y`, `grid`, `add connect`, `done`, `oops`,
  `cancel`, `help`)
- set PCB rules from the schematic, as Altium's directives do: the
  Directive tool puts a marker on a wire that gives its net a net class
  and rules (impedance, differential impedance, width, gap, clearance,
  longest length). Update PCB makes the class and the rules on the board
  (`Width_<class>`, `DiffPairsRouting_<class>`, `Clearance_<class>`,
  `Length_<class>`, scoped `InNetClass` or `InNet`, ahead of the board's
  defaults). An impedance rule is impedance driven: the router takes the
  width that gives that impedance on each layer's stack-up. Altium
  directives with a ClassName (and their other parameters) are read and
  written back
- draw and edit library symbols: Symbol editor… opens a `.SchLib` (or a
  new library) with a canvas for the body and pins (pin, line, rectangle,
  ellipse, polygon and text tools), a pin table (number, name, electrical
  type, direction, length, hidden, bubble, clock), parts A, B… for
  multi-part components, the component's designator, comment, footprints
  and parameters, and a wizard that lays a box symbol out from a pasted
  pin list. Save writes the `.SchLib`; Update sheets redraws the placed
  parts from the edited component, wires following moved pins
- place new parts from symbol libraries: Place symbol… (or P) opens an
  Altium `.SchLib` or integrated library `.IntLib` (the libraries an Altium project lists open by
  themselves, and opened ones are remembered). Find a symbol by name or
  description, see it drawn with its pins and footprint, and Place it: it
  follows the pointer until a click drops it (Space turns it, Esc takes it
  back). It gets the next free designator; a later unit of a multi-part
  part (U1B) joins the first placed part still missing it. Update PCB adds
  it to the board when its footprint is on the board, in the open
  footprint library or in an open `.IntLib`
- check the bill of materials (Reports → Bill of materials with part
  data…): each part number's lifecycle, stock and price from a parts
  file or a Mouser lookup (your own free API key), with obsolete, end of
  life and short-stock parts, missing part numbers and the cost for N
  boards
- lay out rigid-flex boards (Design → Rigid-flex zones and bends…): zones
  with their own layers (flex, rigid, stiffened), bends with radius,
  angle and fold line, read from ODB++ too, and the IPC-2223 flex checks
  (vias and parts in flex, bend radius, tracks across bends); the 3D
  view folds the flex at its bends (Fold slider)
- open fabrication data: a folder or `.zip` of Gerber and drill files, several
  files at once, or an ODB++ job (`.tgz`, `.zip` or folder). Each file's layer
  is recognised automatically and the board is rebuilt with copper, holes,
  vias, silkscreen, outline and nets; "Rebuilt from N files" shows what each
  file was taken as and why. File → Save as Trace board keeps the result
- save any open board as a KiCad board (File → Save as KiCad board), to keep
  working on it in KiCad 7 or later, or as an Altium board (File → Save as
  Altium board), which writes a `.PcbDoc`. A board opened from a binary
  `.PcbDoc` is saved over that file's own records: everything Trace did not
  change (rules, classes, pour settings, dimensions, 3D bodies, unions,
  unique ids) is kept exactly as Altium wrote it, and only the edits are
  written (moved, turned or flipped parts with everything they own, new and
  removed routing, net changes, new parts). Each save is read back and
  checked; a file already there is kept as `.bak` first
- see tracks, pads, vias, copper pours, silkscreen and the board outline
- turn the board in 3D (the 3D button, or 3): solder mask, exposed pads,
  silkscreen, holes and the parts: Altium boards show the 3D (STEP) models
  stored in the file, loaded in the background; other parts get a simple
  body sized from their pads. Drag to turn, right-drag to pan, B to flip
  over, choice of mask colour
- see each via's hole, layer span (such as 1-4) and net, coloured by span,
  and net names on tracks and pads as you zoom in
- zoom (scroll), pan (drag), flip to the bottom (B), fit (F)
- show or hide each copper layer; double-click a layer to show only that one
- measure (M): click two points to get the distance and the x/y offsets in
  mil and mm; clicks snap to pad and via centres and track ends
- click a track, pad, via or pour to select its net and see its length, via
  barrels, routing state and pair skew; or search a net or part by name
- review every differential pair in the bottom panel, sorted by problem,
  click one to zoom to it, and export the list to CSV
- set length rules in the Constraint Manager (the Constraints button, or C),
  in the style of Allegro's: groups of nets (all nets, a net class, a pair
  class, a name pattern such as `DDR_DQ*`, or a list) with a minimum and
  maximum length, a match tolerance, a maximum pair skew and a maximum via
  count. A matched group matches its members to the longest one, to a
  member you pick, or to a set value; by length, or by propagation delay
  in ps as Allegro's relative propagation delay does (each layer at its
  own speed, so a track on an outer layer counts as faster than the same
  length inside); and each differential pair can count as one member.
  The tuner (T) tunes to the group's target, delay included, and failing
  nets also show in the design rule check list (Length). Altium boards start with their own
  Length and Matched Length rules. Every net is checked as you edit, failing
  nets are listed with how far off they are, and clicking one selects it on
  the board. Your groups are kept per board in Trace's settings; the design
  file is never changed
- route tracks (the Route button, or X): click a pad, via or track end to
  start, click to place corners (Shift+Space cycles 45°, 45° arc, 90°,
  90° arc and any angle; Space flips the bend), V / Shift+V for a via to the next
  layer down / up (the Via list on the route bar: Auto takes the
  narrowest via the board uses that joins the two layers, stacking
  microvias and buried vias end to end where needed; or pick a through,
  blind, buried or micro via, each with its own size, and + adds a span
  the board does not use yet), Backspace to take back a corner or a
  whole via stack, and the route ends on
  copper of its own net. Obstacles are handled as in Altium (Shift+R or
  the list on the route bar): Walkaround hugs what is in the way at 45°
  and stops short when there is no way round; Push obstacles moves tracks
  and vias of other nets aside, and whatever they run into after them,
  and stops at pads; Hug and push goes round pads close to them and
  pushes the rest (shown in blue, placed with the route; Ctrl+Z puts them
  back); Stop at obstacle draws a route that breaks
  clearance red and does not place it. Starting on a net of a differential pair
  routes both nets together at the width and gap the Impedance window
  works out for the pair. Ctrl+click several pads (or track ends) to
  gather a bus, then click to route it: the nets run side by side in the
  order of their pads, at the track width and the Bus gap, joining their
  pads with 45° jogs; V puts a row of vias across the bus; landing on a
  pad of one of its nets ends every track on its own net's pad. Match bus
  then brings the bus's nets to the length of the longest (or the Target
  box) with meanders where they fit. Ctrl+Z / Ctrl+Y undo and redo; Delete
  removes the clicked track or via; Shift+Delete unroutes the selected net
- move parts as in Altium: press on a part and drag it; Space turns it 90°
  about the cursor, L flips it to the other side, Escape puts it back. Its
  pads, silk and 3D model go with it, tracks that end on its pads stretch
  to follow, and a ratsnest shows where its unrouted pads connect. Pours
  are poured again around it, and the design rule check runs again
- select many things at once: Shift+drag a box (left to right picks what
  is wholly inside, right to left what it touches), Ctrl+click to add or
  take away, Ctrl+A for everything. Drag the selection to move it, arrows
  nudge it 5 mil (50 with Shift), Ctrl+R turns it 90°, Delete removes it.
  Edit > Align lines up the selected parts and vias (left, right, top,
  bottom, centres) or spreads them out evenly
- copy, cut and paste (Ctrl+C, Ctrl+X, Ctrl+V): the copy lands at the
  cursor. Pasted parts get the next free designators (R12 gives R13…) and
  no nets; tracks and vias pasted alone keep their nets, so a via pattern
  can be copied along a line
- draw and edit shapes (the polygon icon, or Edit > "Draw and edit
  shapes"): pours, copper regions, keepouts, pour cutouts and the board
  outline, corner by corner (kept to 45° if you like) or as a rectangle,
  on the current layer and the net typed or selected. In Edit mode click a
  shape, drag its corners, drag the middle of an edge to add a corner,
  Ctrl+click a corner to take it away, drag inside to move it, Delete to
  remove it. Pours are poured again after each change and stop at the
  board edge. The Shape window sets a pour's net, dead copper, pour order
  and how it joins its net's pads and vias: by the board's rules, or set
  on the pour for through-hole pads, surface pads and vias each as direct,
  thermal relief (air gap, spoke width, 2 or 4 spokes, straight or 45°) or
  not joined
- place text (the A icon) on the silkscreen, a copper layer or a
  mechanical layer, mirrored on the bottom; and linear dimensions (the
  dimension icon): click two points, then where the line sits, and the
  length is written on it in mil, mm or inches
- toolbars as in Altium: icons for files, undo, zoom and views under the
  menu, an Active Bar over the board for the tools, and layer tabs under
  it (click to make a layer current, right-click to hide; LS or Shift+S
  single layer mode; + / - next and previous layer)
- tune lengths (the Tune button, or T): click a track or an arc to add
  meanders (round an arc the bumps bend with it) until the net meets its target from the Constraint Manager, its
  pair partner or the Target box; Space puts them on the other side. The
  tuning bar picks what to tune (Shift+T): one net, both legs of a pair
  together (its mean length), or a pair's phase (small bumps on the
  shorter leg, away from its partner, until the skew is zero), and the
  bump run (Tab): accordion, trombone or sawtooth. Bends are never square:
  each is mitered (at an angle you set, 5 / 6) or an arc, with its size
  as a share of the room at the bend (7 / 8). A
  gauge by the cursor shows the length (or skew) now, with the bumps, and
  the goal with its tolerance and skew limit: green when it passes. 1 / 2
  change the spacing, 3 / 4 the height, as in Altium
- check impedance (the Impedance button, or I): the board's stack-up with
  editable thickness and Er per layer, the trace width for the single-ended
  target and the width and gap for the differential target on each copper
  layer, the delay in ps/inch, a width and gap calculator, and the Z0 or
  Zdiff of every routed net and pair against its target. Per-net rules set
  other targets by name pattern (USB pairs start at 90 Ω, PCIe at 85 Ω).
  Stack-up edits and rules are kept per board in Trace's settings
- simulate a signal (View → Signal simulation (IBIS)…): select a routed
  net, pick the driver and receiver pins, load their IBIS files (`.ibs`)
  and models, and set the bit rate, corner (typical, slow, fast) and
  termination (none, to a voltage, or across a pair). Trace builds the
  route as transmission lines from the copper (impedance and delay of each
  track from the stack-up, via barrels, stubs as branches; pairs at their
  odd-mode impedance), drives a PRBS7 pattern through the IBIS buffers and
  packages, and shows the waveforms at the driver and receiver and an eye
  diagram with its height and width. Track loss takes in the copper (DC
  resistance, skin effect, roughness) and the dielectric's loss tangent,
  each layer's own from the stack-up (Altium's Df is read; the Impedance
  window shows and edits Df per dielectric and roughness per copper
  layer), with values set in the window (presets from FR-4 to Megtron 6)
  where the stack-up gives none, and reports the loss at half the bit
  rate. Crosstalk drives the nets that run beside the route (with
  the same driver and receiver models, pairs against each other, each with
  its own pattern) and adds their near- and far-end crosstalk; the window
  lists them and gives the noise at the receiver and the eye without it.
  Save picture… writes it as SVG
- see analysis results on the board: the EMI check marks each finding
  and draws the nets with a high finding red, the thermal solve lays its
  temperature map and each part's junction temperature over the board,
  and the bus simulation colours each bit's net green (meets timing) or
  red (fails). The "Results on the board" box in the corner hides or
  removes each one. Every long job (solves, optimisers, tuners, the
  autorouter) has a Cancel button beside its spinner
- see thermal density maps: the thermal window shows temperature, heat
  flux density |k∇T|, temperature gradient, the power density the parts
  put into the board and the heat each face gives the air, on any slab of
  the stack-up (copper layers and the dielectric between them) or in side
  views through the hottest point, on one colour scale per quantity, and
  lays the chosen slab's map over the board. Save writes every quantity on
  every layer as one SVG page and a GIF that sweeps down through the
  layers (`trace thermal ... maps.svg maps.gif`, `--sweep x|y` for side
  views moving across the board)
- export ODB++ (File → Export ODB++): one `.tgz` job with every copper,
  mask, paste, silkscreen, drill (plated, non-plated, blind and buried
  spans) and mechanical layer, the board profile, both component layers,
  the EDA netlist that ties each pad, via, track and area to its net and
  pin, and the stack-up (copper weight, dielectric thickness, Er and
  material). ODB++ jobs read in Trace also take their stack-up from the job.
- export fab outputs (File → Export fab outputs): one `.zip` with Gerber X2
  for every copper layer, solder mask, paste, silkscreen, mechanical layer
  and the board outline (Altium names: GTL, G1…, GBL, GTS, GTO, GKO…),
  Excellon drill files (plated, non-plated, and one per blind or buried
  span, slots routed), an IPC-D-356A test netlist, a pick-and-place file
  and a bill of materials. Copper carries X2 net, part and pin attributes.
  Mask and paste follow the board's expansion rules and each pad's own
  settings (manual expansion, tenting, no paste); silkscreen text from
  Altium boards is drawn in a stroke font
- edit the design rules (Design > Rules): Altium's rule tree by category
  and kind, scopes checked as you type (Test counts and Select shows what
  a scope takes), priorities, typed constraints with per-layer widths and
  pair gaps, defaults for boards without rules, and the rule that wins for
  any net. The router starts each route at its net's rule width,
  clearance, via and pair sizes; rules are saved back into the PcbDoc
- check design rules (the DRC button, or D): clearance, short circuits,
  track width and unrouted nets, from the board's own Altium rules (per
  object type, by priority, net, class, part, footprint and part class
  scopes); and the manufacturing rules: hole size, hole to hole, annular
  ring, solder mask slivers, silkscreen over mask openings or pads,
  silkscreen of one part on another's, parts too close to each other
  (component clearance, with through-hole and SMD part scopes), and
  copper near or over the board edge. Live is on by default:
  the board is checked again in the background after every edit, the
  count shows in the status bar, and markers on the board show where.
  Click a violation to zoom to it. Boards without rules (Gerber, ODB++,
  Allegro) are checked for overlapping copper of different nets only
- edit footprints (the Footprints button): open an Altium `.PcbLib`, the
  footprints of an `.IntLib`, or a
  Trace library (`.tracelib`), or take the footprints from the open board,
  each listed with the number of parts using it. Select, drag and nudge
  pads, lines and text; P places a pad numbered after the last, L draws
  silk, courtyard or assembly lines; change a pad's number, place, size,
  turn, shape (round, rectangle, rounded rectangle with corner %,
  octagon), side, hole and plating, or add copies in a row (the step is
  taken from the nearest pad of the same size). Undo and redo, mm or mil,
  grids from 0.01 mm. "Update N parts on the board" gives every part using
  the footprint the new pads and lines in one undoable edit: nets follow
  pad numbers, parts on the bottom are mirrored, pours are poured again.
  Save keeps the library as `.tracelib`; "Save as PcbLib…" writes an
  Altium footprint library (pads with their rounded corners, slots, mask
  and paste, lines, arcs, text and regions). "Place on board" puts a new part
  with the footprint on the board under the cursor, with the next free
  designator (R, C, U... as the board's parts with that footprint use):
  click to drop it, Space turns it, L flips it, Escape takes it away

## Command-line tool

```
trace inspect board.PcbDoc       stack-up, components, nets, classes, rules, primitive counts
trace inspect sheet.SchDoc       symbols with designators, values and pin counts; labels; child sheets
trace pairs board.PcbDoc [5mil]  length of each differential pair (tracks, arcs, via barrels), skew, and open nets
trace view board.PcbDoc          open the board viewer in your browser
trace rules board.PcbDoc         design rules grouped by kind
trace check board.PcbDoc         check the board's length and matched-length rules; lists failing nets
trace drc board.PcbDoc [--all]   design rule check: clearance, shorts, width, unrouted nets, the
                                 manufacturing rules (holes, rings, mask slivers, silk on pads, silk to silk,
                                 part clearance, board edge), and signal integrity (return paths over
                                 plane voids and splits, crosstalk between parallel tracks)
trace impedance board.PcbDoc     stack-up widths for 50 Ω and 100 Ω pairs, and each pair's Zdiff
trace match board.PcbDoc D0,D1,D2 [out.tracepcb] [--target 1500mil] [--amp 40mil]
              [--space L] [--style accordion|trombone|sawtooth] [--bend miter|arc]
              [--miter-angle 45] [--bend-size 50%] [--skew]
                                 match the nets' lengths to the longest (or the target) with meanders where
                                 they fit; with out, save the board tuned. A pair's name (or both legs) tunes
                                 the pair together: one meander on both legs, keeping its gap and skew.
                                 --skew phase tunes each pair instead: bumps on the shorter leg, away
                                 from the partner, until both legs are the same length
trace stubs board.PcbDoc [out.tracepcb]   via stubs longer than their rule allows; with out, backdrill them,
                                 pour again and save the board
trace stitch board.PcbDoc GND out.tracepcb [--grid 100mil] [--stagger] [--via 16/8] [--layers 1-6]
                                 stitch a net's pours and planes with vias on a grid
trace fence board.PcbDoc RF_P,RF_N out.tracepcb [--ground GND] [--ghz 6] [--gap 8mil] [--rows 2]
                                 line the nets' tracks with ground vias on both sides, λ/20 apart at GHz
trace erc project.PrjPcb [--all] [--scope global]  electrical rule check of the sheets (.SchDoc, .PrjPcb or .tracesch)
trace netlist project.PrjPcb [out.txt|out.NET] [--net N] [--part U1]  the sheets' nets, one line each: name and pins (part.pin); .NET: Protel/Altium
trace convert project.PrjPcb sheets.pdf [--sheets a,b,power*]  every sheet (or those named) as one PDF, a page per sheet
trace hierarchy project.PrjPcb [--scope hierarchical]  sheet tree, channels and how the sheets' nets join
trace annotate project.PrjPcb out.tracesch [--all] [--down] [--start 1] [--per-sheet 100]
                                 number parts without a number (or all) in sheet order
trace swap board.PcbDoc U1 A1 A2 out.tracepcb
                                 two pins of a part trade nets, with the routing leading only to each
trace fanout board.PcbDoc U1[,U2] out.tracepcb [--via 18/8] [--layers 1-6] [--in-pad] [--inward]
         [--skip-rows N] [--width 5mil] [--clearance 4mil] [--no-net]
                                 fan out BGA parts: a neck track to a via between the balls (or in the pad)
trace teardrops board.PcbDoc out.tracepcb [--nets a,b] [--smd] [--length 1.0] [--width 0.9] [--remove]
                                 teardrops at vias and through-hole pads (and surface pads with --smd)
trace gloss board.PcbDoc out.tracepcb [--corners] [--keep-dangling] [--no-merge]
                                 tidy routing: duplicates, straight joins, dangling tracks, square corners
trace panel board.PcbDoc 2x3 out.tracepcb [--gap 2mm] [--rail 5mm] [--tabs N] [--vscore]
                                 panelize: copies in a grid with rails, tabs and mouse bites (or V-score),
                                 fiducials and tooling holes; then export fab outputs or ODB++ from out
trace sim board.PcbDoc U1.A3 U2.B7 --ibis drv.ibs [--rx-ibis rx.ibs] [--model M] [--rx-model M]
         [--rate 2G] [--bits 160] [--corner typ|min|max] [--term 50|50@1.65|100diff] [--single]
         [--df 0.02] [--rough 1um] [--lossless] [--no-xtalk] [out.svg]
                                 (--df and --rough set every layer; by default each layer's own from the
                                 stack-up, FR-4 and 1 um where it has none)
                                 IBIS simulation from driver pin to receiver pin: route delay, loss, eye height
                                 and width, crosstalk from nets beside the route; a net with a pair partner is
                                 simulated as the pair (unless --single)
trace convert <file> out.json    export to Trace's open JSON model
trace convert <file> out.kicad_pcb   write a KiCad board
trace convert <file> out.PcbDoc      write an Altium Designer board
trace convert <file> out.xml         write IPC-2581 revision C: stack-up, layers with nets, drills, parts, BOM
trace convert <file> out.dxf         write every layer as a DXF (millimetres, a DXF layer per board layer)
trace convert sheet.SchDoc out.svg   draw a schematic sheet as SVG
trace convert sheet.SchDoc out.SchDoc     write a schematic sheet as an Altium sheet
trace convert sheets.tracesch folder  write every sheet of a Trace schematic as Altium sheets
trace fab board.PcbDoc out.zip   Gerber X2, drill, IPC-356, pick-and-place and BOM (or a folder)
trace fab board.PcbDoc out.zip --x1 --drill-inch --drill-merge --check   X1, inch drills in one file, read back and compared
trace odb board.PcbDoc out.tgz   ODB++ job: layers, drills, parts, nets and stack-up (or a folder)
trace assembly board.PcbDoc out.pdf [--a4]   Assembly drawing: top and bottom views, parts list
trace fabdrawing board.PcbDoc out.pdf [--a4] Fabrication drawing: drill symbols, dimensions, drill table, stack-up, notes
trace reuse board.PcbDoc U1,R1,C1 U2 out.tracepcb   copy U1's block layout onto U2's copy
trace nettie board.PcbDoc NT1 out.tracepcb      mark a part as a net tie
trace autoroute board.PcbDoc out.tracepcb [--nets a,b] [--layers 1,4] [--via 20/10]   route the open connections
trace clear3d board.PcbDoc [--clearance 0.25mm] [--max-top 10mm] [--max-bottom 3mm]   3D clearance and height check
trace testpoints board.PcbDoc out.tracepcb [--both] [--smd] [--report tp.csv]   probe point per net, coverage
trace variants board.PcbDoc       assembly variants; add --variant NAME to fab, assembly, step...
trace step board.PcbDoc out.step [--vias] [--no-parts] [--min-hole 0.3]   STEP (AP214) board solid, part boxes and plated edges
trace field board.PcbDoc         2D field solver on each layer (50/100 ohm widths, delay, loss)
trace field board.PcbDoc 1 11 --ground 6 out.svg   One cross-section, with its field drawn
trace ir board.PcbDoc DVDD --source U19 --volts 1.0 --load U1=2A out.svg   IR drop over a supply net, drop maps per layer
trace optimize launch band=0.5:10 goal=-20 [steps=3] [budget=40] [KEY=mm…]   edge-mount SMA on a coplanar line: matching section for the S11 goal
trace optimize pad board.PcbDoc J1.1 band=0.5:6 goal=-20 [vary=w,void,depth,via] [out=best.tracepcb]   connector pad size and ground cut-out for the S11 goal
trace pdn board.brd VDD_SOC --amps 3 --optimise [--add 2] [--die-c 20n] [--csv z.csv] [z.svg]   PDN impedance vs target, decap optimiser
trace via board.PcbDoc 1 7 --returns 2@30mil via.s2p via.svg   3D full-wave via solve: S-parameters, stub resonance
trace via board.PcbDoc 1 7 --pair 40 --optimise 10 best.s2p   tune a pair's antipad (round or oval) and return vias and pads (--free-pitch: the pitch too; --try-backdrill)
trace via board.PcbDoc 1 7 --fields 6 map.svg   field maps: |E|, |H|, energy and surface current density on cut planes at 6 GHz (map.gif: animated through a cycle)
trace via board.PcbDoc 1 7 --check   solve on two grids and say whether the result converged
trace via board.PcbDoc 1 7 --accurate   refine the grid until converged, extrapolate, S11/S21 with error bars, passivity and causality
trace via board.PcbDoc 1 8 --pair 40 --check openems   run the same via in openEMS (C:\openEMS) and compare: table, compare.svg, both .s2p (--export-openems DIR: model only)
trace sparam check vendor.s4p via.s2p   passivity, reciprocity and causality of any Touchstone file
trace thermal board.brd --power U1=2.5W@jc0.5/jb8,U2=1W --heatsink U1=40x40x15,fins=10 --air 1 --check map.svg maps.gif   3D steady-state temperatures: Tj per part, heatsinks, convection and radiation, grid error bars; density maps of T, heat flux, gradient, power and heat to air per layer and in side views
trace bus board.brd "DDR_DQ*" DDR_DM0 --from U1 --to U5 --strobe DQS0 --rate 3200 --mask 136mV,0.2UI timing.svg   DDR/parallel bus: per-bit eyes with crosstalk, valid windows against the strobe, setup/hold and mask margins (as routed, trained, deskewed)
trace emi board.brd --net CLK=25MHz@2ns,3.3V --limit cispr-b spectrum.svg findings.csv   EMI check: plane gaps and splits, layer changes without return vias, edge traces and stitching; then the EMI simulation of every net, cable, plane and decoupling loop against FCC/CISPR limits
trace emi board.brd --signal "JESD*=12.288Gbps@30ps,0.8V" --cable J1=2m --map near.svg spectrum.svg   EMI simulation with your sources and cables, near-field map at the worst frequency
trace zcheck board.PcbDoc --diff "USB*=90" --rule "*RF*=50" report.csv   every controlled trace and via kind against its target impedance
trace path board.brd J401.1 U101.A5 --model "C3?=cap.s2p" --model T301=balun.s3p path.s2p path.svg   whole-path loss: every trace, via and part between two pins cascaded (IL/RL, Touchstone)
trace path board.brd J301 --load chip.s1p --tune 1-6 --fit "C30?" tuned.s2p   choose E12 L/C for the empty (TBD/DNI) match sites for the best return loss into the chip
trace path board.brd U5.A3 J2.1 --eye 10 --amp 0.8 --eye-svg eye.svg   PRBS eye at the far end from the path's pulse response: height, width, jitter, worst case
trace path board.brd U5.A3 J2.1 --eye 16 --eq auto --eye-svg eye.svg   the same with transmit FFE and receive CTLE picked for the widest worst case eye
trace path board.brd HDMI_D1_P --eye 3.4 --xtalk   the eye with the nets beside the path switching too (NEXT/FEXT closure per net)
trace rf board.brd --band 0.5-6 --load "RX*=rx_port.s1p" --out rf   whole-board RF report: every coax connector path to its chip, IL/RL per path in one table, where each reflects and loses most
trace lc 47nH --case 0402 --family LQW15AN --band 0.1-6   chip L/C parasitics: SRF, Q, ESR/ESL and impedance over the band (the models trace path / trace rf use)
trace compare old.PcbDoc new.PcbDoc changes.csv   design compare: parts, nets (renamed, pins joined or left), routing per net, classes, pairs, rules, stack-up
trace flex board.tgz --radius B1=120 flex.txt   rigid-flex: zones and their layers, bend radius (IPC-2223), vias, parts, corners and stacked tracks in bends
trace bom board.PcbDoc --boards 50 --parts parts.csv --mouser KEY bom.csv   BOM with lifecycle, stock and price per part number; obsolete, short stock, missing part numbers, cost for 50 boards
trace via board.PcbDoc 1 7 --target 50 --fab drill=8-16,ring=4,antipad=20-70   size the via to 50 ohm within the fab limits, judged on the converged grid (--quick for one finer grid; add --optimise 10 for best RL+IL)
trace pairsize board.PcbDoc 3 --zdiff 100 --ghz 8   every width and gap for 100 ohm on a layer, ranked by loss
trace cascade chip.s1p via.s2p --line 50@500@3.4   return loss into vias and lines ending in a chip's port model
trace stackup board.brd stack.txt   the board's stack-up as text; edit it, then any command takes --stackup stack.txt
trace validate                   accuracy checks of every solver against exact answers and finer grids
trace symbols lib.SchLib [out.svg]     list a schematic library's (or IntLib's) symbols; draw them all as SVG
trace symwizard pins.csv NAME lib.SchLib [--split-power]   add a box symbol laid out from a pin list
trace update-symbols sheet.SchDoc lib.SchLib out.SchDoc    redraw a sheet's placed parts from a library
trace footprints lib.PcbLib [out]   list a library's (or a board's) footprints; save as .tracelib or .PcbLib
```

Every command also takes an Allegro `.brd` (versions 16.0 to 23.x), a Gerber
folder or `.zip`, or an ODB++ job.

```
trace layers gerbers.zip         which layer each file was taken as, and why
```

Gerber import reads RS-274X with X2 attributes, aperture macros, step and
repeat and block apertures, plus Excellon drill files with slots. Layers are
recognised from X2 file functions, Altium layer comments, the extension
conventions of Altium/Protel, Eagle and OrCAD, KiCad file names, and finally
the content itself. Without X2 net attributes, nets are traced through the
copper: on six KiCad demo boards (about 19,000 objects) the traced nets match
KiCad's own netlist exactly. When an IPC-356 netlist comes with the
Gerbers, as Allegro and most other tools write one, it names the nets and
parts. Allegro artwork and drill files are recognised from Allegro's own
layer comments and tool tables. ODB++ jobs take their nets and parts from
the job's netlist and component files.

KiCad export writes copper, pads, vias (including blind and buried), pours,
silkscreen and the outline, with nets and parts. Pads and vias whose copper
changes from layer to layer keep that copper. To check it, Gerbers plotted
by KiCad from the exported board were traced again: the nets match the
source on 15 boards from Gerber, ODB++ and Allegro files, including a
16-layer board with 25,700 blind and buried vias.

Altium export writes a `.PcbDoc` with the layer stack, outline, nets, parts,
tracks, arcs, vias and pads (full-stack where the copper differs by layer),
and pours as copper regions. Each exported board was read back with Trace's
own Altium reader and matched the source on 12 boards; opening the files in
Altium Designer itself has not been checked yet. Designators, classes and
rules are not written.

Fab outputs were checked against the Gerbers TI made in Altium for the
16-layer DAC39RF12 EVM: drawn at 25 µm, every copper layer, both mask and
both paste layers differ by under 0.5 % of their area, and the drill files
hold the same holes. Reading the outputs back gives all 375 nets.

Tested on an 18-layer Altium board with 2,370 parts, 2,252 nets and 137 differential
pairs: it reads in about 0.3 s. A 22-layer Allegro board with 2,079 parts and
1.07 million records reads in about 0.7 s.

## Limits to know

- Lengths include tracks, arcs and via barrels between the layers used, but
  not package pin delays. Nets joined through copper pours are checked for
  completeness when the pour's copper is on the board (or Trace poured it);
  nets of hatched or shelved Altium pours are not.
- Routing checks clearance to tracks, pads, vias and drill holes of other
  nets. Pours on Altium boards are poured again after edits, and pours
  saved without their copper are poured when the board opens. On TI's
  DAC39RF12 EVM (16 layers, 46 pours) Trace's pour is within 1% of TI's
  Gerbers by copper area, and the design rule check finds the same as on
  TI's own copper. Polygon cutouts, removed via pads, and connect rules
  for kinds of pads, hole sizes, parts, layers and rooms are followed;
  clearance rules for pours are taken per net (not per room), necks are
  not removed, and the board edge is kept by the
  board outline clearance rule (TI's copper came 10 mil closer). Pours
  from Gerber, ODB++ and Allegro files are not poured again.
  Moving a part stretches only the last segment of each track on its
  pads, so moving far leaves long diagonal segments to tidy up; tracks on
  surface pads stay behind when the part is flipped. Silk follows parts
  on Altium boards (other formats do not say which silk is a part's).
  Push never moves pads or arcs, gives up after 64 lines of track and 32
  vias or about a tenth of a second, and pushes arcs' tracks only up to
  the arc.
- The design rule check judges clearance rules on the two objects
  themselves where their nets alone cannot decide: parts and footprints,
  layers, and rooms (`WithinRoom`, `TouchesRoom`; a room the board does
  not define holds nothing). Rooms are drawn as dashed outlines with their
  names. A rule whose scope it still cannot judge is taken as possibly
  applying, and the smaller gap of it and the rule that surely applies is
  used, so it errs towards fewer reports. Routing (interactive, push and
  autorouter) keeps each net's own clearance rule against everything,
  rules between two groups of nets (class to class, net to class) only
  between those nets, and room rules for copper touching the room; where
  several apply it keeps the largest. Component clearance takes each part as the rectangle around its
  pads (turned with the part), not its 3D body, so a part whose pins
  spread wide reaches further than its body does; a part wholly inside
  another's rectangle (under a shield can) is not reported, and heights
  are not checked. Free silkscreen is not checked against itself. Height
  and net antennae rules are not checked yet.
- Return path: a copper layer whose pours and fills cover at least 30% of
  the board is taken as a plane. A signal track is reported where it runs
  more than 50 mil (or five track widths) over no copper of the planes
  just above and below it, and where the nearest plane under it changes
  from one net to another (a split between power islands) with no other
  plane as near. Clearance around the track's own vias and pads is not
  counted, and nets that own plane copper are not checked. Altium
  internal plane layers (negative planes) are not read yet. Crosstalk:
  tracks of two nets on one layer running side by side within a gap for
  longer than a limit in total. Altium Parallel Segment rules are used
  where the board has them; otherwise nets of differential pairs are held
  to the 3W rule (no more than 250 mil within two track widths of another
  net). Each report estimates the coupling as 1 / (1 + (D/H)²); tracks on
  neighbouring layers (broadside coupling) and arcs are not compared. On
  TI's DAC39RF12 EVM this finds one track over a plane void and no
  crosstalk.
- Via stitching and fences (Edit > Via stitching and fences…, `trace
  stitch`, `trace fence`): stitching tries a grid of spots (fixed to the
  origin, so stitching again lines up and adds nothing) over a net's
  copper areas on the via's layers; a fence tries spots along each track
  and arc of the selected net (and its pair partner) at the track's half
  width plus the gap, on both sides, a twentieth of a wavelength apart in
  the highest Er beside those layers. A spot is kept only if the via stays
  inside the board, clear of its edge and slots, keepouts and pour
  cutouts; keeps the clearance to every track, pad, hole and via on every
  layer it passes; lands fully on the net's own copper on two layers
  (stitching) or one (a fence); and, on its end layers, stays clear of
  other nets' copper. Other nets' planes on the layers between get a
  round clearance hole cut; pours are poured again. Vias of the net
  already there count, so spots too near them are left out.
- BGA fanout (Edit > Fanout…, `trace fanout`): the grid pitch is the
  median distance from each surface pad on the part's outer layer to its
  nearest neighbour; each pad's via goes half a pitch out diagonally, to
  the corner of its grid cell on the side away from the part's centre (or
  towards it), and a neck track joins them on the outer layer at the width
  rule (no wider than the pad). Via in pad puts the via at the pad's
  centre. A via is kept only if it and its neck keep the clearance to
  every track, pad, hole and via, to vias placed before it, and, where the
  via has pads, to other nets' fixed copper; planes of other nets on the
  layers between get a round clearance hole cut, joined where holes meet.
  Pads with a track of their net ending on them, or a via in them, count
  as routed and are left alone.
- Via stubs and backdrilling: a via's stub is the barrel beyond the
  outermost layers its net joins it on (track and arc ends, pads, pours
  through relief or solid), measured from the stack-up (a stack-up without
  thicknesses is taken as 62 mil). The longest stub allowed comes from the
  board's back drilling rule (Altium's BackDrilling: `MAXSTUBLENGTH`,
  `HOLEOVERSIZE`, top and bottom switches) or, without one, 10 mil on nets
  of differential pairs. Edit > Backdrill long via stubs drills those vias
  from the side with the stub, down to just short of the layer they join
  (8 mil is taken as what the drill leaves), with a drill 8 mil over the
  hole unless the rule says otherwise; Altium boards with a back drilling
  rule are backdrilled so when they open, as Altium does for its drill
  files. Pours keep clear of the backdrill on the layers it drills
  through. The design rule check reports stubs still too long, backdrills
  that cut a layer their via joins, and copper of other nets too close
  to a backdrill. Fab outputs get one Excellon file per side and kept
  layer (`BACKDRILL-BOTTOM-L11-L16.DRL`, Gerber X2 `BackDrill`), and ODB++
  one drill layer spanning the layers drilled. Backdrills are not read
  from ODB++, Gerber or Allegro files, nor written to Altium or KiCad
  boards (Altium recomputes them from its rule).
- Field solver: impedance, delay, coupling and loss come from a 2D
  finite-volume solve of each cross-section (Impedance window, signal
  simulation, `trace field`, `trace impedance --field`). It is
  quasi-static: Er and Df do not change with frequency, copper is
  rectangular (no etch trapezoid), every adjacent copper layer is taken
  as a solid reference plane, and pour on only one side of a track is
  taken as the mean of none and both sides. A whole board solves in
  seconds to tens of seconds the first time; results are kept after.
- Power integrity (IR drop): DC voltage drop over a supply net's pours,
  tracks and vias from the source part to the loads (View > "Power
  integrity (IR drop)…", `trace ir`). The return path (ground) is taken
  as ideal, current spreads evenly over each load's pads, and copper is
  at 20 °C (no self-heating).
- PDN impedance: the supply's impedance from 100 kHz to 1 GHz as each
  load sees it, from the plane pair (a grid of cells with the dielectric's
  capacitance and loss and the planes' skin-effect resistance and
  inductance), the decoupling capacitors (capacitance, ESR, ESL by case
  size, plus a mounting inductance from the via length) and the regulator
  (R + L). The target is V × ripple / current step. The optimiser changes
  values or takes capacitors off while the worst excess over the target,
  up to the band edge, gets smaller (View > "PDN impedance and decaps…",
  `trace pdn`). Only the main plane pair is modelled (no spreading
  through other planes); the chip's package and die are one capacitance
  behind one inductance, when given; capacitors without a value read
  from the board get a typical one for their case; the regulator is a
  fixed R + L and a ferrite bead an inductance with its loss across it,
  from its rating.
- Via solver (3D FDTD): results are scaled back to passive where the
  grid's errors give more power out than in, and `--check` compares two
  grids. Metal is perfect and thin (copper thickness is
  folded into the dielectric), the dielectric lossless by default, round
  holes and barrels are built from the grid's cells, every copper layer
  named like a plane (GND, PWR, VCC, VDD, VSS, PLANE) is a full plane
  with an antipad (or every other layer, when none is named so), and the
  traces of a pair enter their vias at the vias' pitch. S-parameters are
  normalised to the traces as the grid sees them; for the small wave
  back from the far port, S22 is taken equal to S11. A solve takes from
  seconds to minutes (more for thin traces and tall boards). Metal edges
  are drawn a third of a cell inside their true edges (the one-third
  rule), which brings the grid's trace impedance to within 1% of the 2D
  solver.
- Optimisers: the via optimiser is a coordinate search over the antipad,
  oval or round, the return vias' count and distance, and (if asked) the
  pair's pitch, keeping 4 mil of copper clearance (or the start's own, if tighter), on quick coarse solves, with the winner solved again in full;
  it finds a good setup near the start, not a proven global best. The
  pair cross-section search keeps the copper rectangular and takes the
  next pair three heights away unless told.
- Accuracy (`trace validate`, 0.43.0): the field solver is within 1% of
  Cohn's exact stripline and coupled-stripline values and of Hammerstad
  and Jensen's microstrip; IR drop within 1.5% of ρL/wt; the 3D solver's
  straight line reflects below −45 dB, its line impedance is within 1% of
  the 2D solver's, and a stub's notch moves about 2% from 2 mil to 1 mil
  cells. It has not yet been compared with another 3D solver or with
  measurements.
- Assembly drawings: File > Export assembly drawing (PDF)… (or `trace
  assembly`) writes the top view, the bottom view seen from below
  (mirrored), and the parts list grouped by value and footprint. Part
  bodies are the box around each part's pads and silk outline, as Trace
  does not read Altium's assembly or courtyard layers; pin 1 is marked on
  diodes and parts with 3 or more pins. Text is Helvetica, so a few
  characters outside Latin-1 print as "?" (Ω prints as "Ohm").
- Test points: Edit > Test points… (or `trace testpoints`) picks one
  probe point per net for bed-of-nails or flying-probe test, on vias and
  through-hole pads (surface pads when allowed), clear of parts, the edge
  and the other probes, and lists the nets it could not reach and why.
  The fab outputs then include a test point report.
- Assembly variants: Edit > Assembly variants… (or `trace variants`)
  lists the builds of the board and which parts each leaves off or
  changes; Altium project variants come in with the PcbDoc. Pick one for
  the outputs (or pass `--variant name` on the command line): BOM, pick
  and place, assembly drawing, IPC-2581, STEP and the 3D view follow it.
- Design reuse: Edit > Copy block layout… (or `trace reuse`) places and
  routes another instance of a laid-out block the same way: its parts are
  matched through their nets from one anchor pair, and the block's
  routing is copied with the copy's nets.
- Net ties: Edit > Net tie: mark selected parts (or `trace nettie`) lets
  a part's own copper join its nets without a short in the rule check.
- Autorouter: Edit > Autoroute… (or `trace autoroute`) routes the open
  connections with tracks and through vias around what is on the board,
  following each net's width and clearance rules, on the layers chosen
  (planes left out). Runs in the background; one undo step.
- 3D clearance: Edit > 3D clearance… (or `trace clear3d`) checks the part
  bodies (their 3D models, or boxes from the pads for parts without one)
  for collisions and a least room between them, parts taller or lower
  than the board's Height rules or a limit per side, and bodies over the
  board edge. Click a finding to show the parts.
- Fabrication drawing: File > Export fabrication drawing (PDF)… (or
  `trace fabdrawing`) draws the outline with every hole marked by its
  size's symbol, the overall dimensions and the drill table (size,
  plated, layers, count) on one sheet, and the stack-up with notes
  (material, thickness, class, smallest track and gap, hole tolerances,
  impedance and backdrill notes when they apply) on the next. The notes
  are typical defaults (ENIG, green mask, IPC class 2): check them before
  sending.
- STEP: File > Export STEP (3D)… (or `trace step`) writes an AP214 model
  in millimetres for mechanical CAD: the board as a solid with its
  outline, cut-outs and round or slotted holes (vias too with `--vias`),
  and each part as a coloured box sized from its pads, named by its
  designator in one assembly. Holes that cross the board edge, a cut-out
  or another hole are left out and counted. The parts' own STEP models are
  not merged in yet. Checked with OpenCascade: every solid valid.
- IPC-2581 and DXF: File > Export IPC-2581… and Export DXF… (or `trace
  convert` to .xml or .dxf). IPC-2581 revision C holds the stack-up, the
  layers with their nets, the drills, the parts and the BOM; it has been
  checked to be well-formed, not yet against IPC's schema. The DXF (R12)
  has a layer per board layer, mask, paste and drills.
- Panelization: File > Panelize… (or `trace panel`) lays copies of the
  board out in a grid and opens the panel in place of the board, unsaved.
  Copies come apart by tabs with mouse bites across a milled gap (2 mm by
  default; one tab per 2 inches of edge unless a count is given, 0.5 mm
  holes at 0.75 mm pitch) or by V-score (boards butted, score lines drawn
  on the first free mechanical layer). Rails top and bottom (5 mm) carry
  three fiducials on each outer copper layer and four 3.2 mm tooling
  holes. The panel's outline is its outer edge and the milled gaps are
  slots, written to the Gerber outline, ODB++ profile and KiCad Edge.Cuts;
  mouse bites go in the NPTH drill file. Each copy's nets and designators
  get a `_2`, `_3`… suffix, and the design rule check maps them back to
  the original names so the board's rules apply to every copy, and treats
  the milled gaps as board edge. Saved as an Altium board, a panel keeps
  only its outer outline (the slots are not written).
- Fab outputs draw text in one stroke font, so silkscreen text is placed
  and sized as in Altium but its letters are shaped differently (TrueType
  text too). Text on mechanical layers and Altium special strings other
  than part parameters are left out. The BOM groups parts by value, part
  number, maker, description and footprint; it does not know variants or
  parts not fitted.
- Length tuning places one row of bumps on one track or arc (or one
  coupled run of a pair: two parallel tracks, or two arcs round one
  centre) at a time; pick another if one is too short for the length
  needed. Bumps do not carry on round a corner from one track to the
  next. Round an arc, miters and sawtooth slopes are straight chords of
  the bent shape.
- Matching a bus (Match bus, `trace match`) tunes each net on its own,
  longest straight tracks first: a meander keeps the clearance from other
  copper and from the meanders placed for the other nets, and may stay as
  close as the straight track already was to a neighbour inside the
  clearance (a pair partner at the pair gap). Where no meander fits, as
  between the inner tracks of a tight bus, the net is reported short.
  Both legs of a pair meander together, at their gap, to the pair's
  mean length. The bus router
  walks round obstacles as one band and checks each track against the
  other lanes' pads; bring the bus in square to its far pads (a corner
  first) so the jogs can land.
- Signal simulation takes a pair as two lines at its odd-mode impedance.
  Loss uses closed-form estimates: copper current on the faces towards the
  planes, Hammerstad's roughness factor, the loss tangent next to each
  layer (a via takes the stack-up's mean), and a characteristic
  impedance that does not change with frequency. Altium files carry no
  copper roughness, so it is the window's value until set in the
  Impedance window (kept in Trace's settings for the board). Crosstalk is counted only
  between parallel straight tracks on the same layer, within four
  dielectric heights (50 mil at most), from the eight strongest nets, and
  the victim does not disturb its aggressors (weak coupling); coupling
  between layers, at vias and on arcs is left out. Aggressors are driven
  from their pad nearest the route's driver into their farthest pad.
  Drivers switch along their IBIS
  [Ramp] (the rising and falling waveforms are read but not yet used), so
  edges are approximate for buffers with strong pre-emphasis. IBIS-AMI,
  [External Model], submodels and series models are not supported; a pin
  not in the file's [Pin] table needs a model named.
- Impedance uses closed-form models (Hammerstad–Jensen microstrip, Wheeler
  stripline, IPC-2141 coupling). Every copper layer is taken as a reference
  plane and solder mask is ignored, so expect a few percent against a field
  solver such as Polar Si9000.
- Schematic pins stored as binary records are given to the part before
  them; the text form is exact. The schematic viewer uses one font for all
  text, so Altium's bold, italic and font faces are not shown. Harness
  connectors are drawn in Trace's own style; harness definition files
  (`.Harness`) are not read, so a harness's members are its connectors'
  entries.
- Schematic nets are joined within a sheet (wires, labels, power ports,
  ports); across sheets they are matched to the board through part pins.
- Update PCB and the ERC join the sheets as the project's net identifier
  scope says. Repeat() sheet entries (a bus split across channels) are
  taken as one net for every channel. Update PCB moves tracks, arcs and vias with their pads when every pad
  they join goes to the same new net; copper that joins pads now on
  different nets stays, and the DRC shows what to reroute. A part new on the sheets is put beside the board with
  its nets when its footprint is in the open footprint library or on
  another part of the board; otherwise it is listed for placing by hand.
  Parts deleted from the sheets come off the board (tick "Keep parts
  removed from the sheets" to leave them); a changed footprint on the
  sheets is not carried over yet. New parts come from
  copies or from `.SchLib` and `.IntLib` libraries.
- Save as Altium writes sheets as `.SchDoc`. Records that still draw what
  they drew are copied from the sheet's own `.SchDoc` unchanged (parts with
  all their units, parameters and models; directives, notes, templates).
  Edited and new things are written from what the sheet shows: a moved,
  turned or copied part, new wires, labels and parts. A part turned in Trace
  is written with its pins and graphics where they now are, not as a
  rotated part, and buses are written as plain lines. A file already in the
  folder is kept as `.bak` first.
- Footprint libraries are read from `.PcbLib` and `.IntLib` and saved as
  `.tracelib` or `.PcbLib` (an `.IntLib` is never written); 3D bodies and text
  on mechanical layers are left out, so a `.PcbLib` saved by Trace has no
  3D models. Updating parts keeps their designator and value text where
  it was.
- Hatched and shelved Altium pours are not drawn (solid pours are).
  Allegro pours are drawn.
- Traced Gerber nets get names like `Net-042`, since bare Gerber files do not
  carry net names. Parts are only known when the files carry X2 component
  attributes or come from ODB++.

## Layout

| Crate | Purpose |
| --- | --- |
| `crates/trace-core` | Format-neutral design model (lengths in nanometres) |
| `crates/trace-altium` | Altium `.PcbDoc` / `.SchDoc` / library reader, and `.SchDoc` writer (OLE compound files) |
| `crates/trace-allegro` | Allegro `.brd` reader, ported from KiCad's Allegro importer |
| `crates/trace-kicad` | KiCad schematic, board, footprint and symbol reader |
| `crates/trace-gerber` | Gerber, Excellon, IPC-356 and ODB++ import with layer detection and net tracing |
| `crates/trace-export` | Writes boards in other tools' formats (KiCad, Altium) and fab outputs (Gerber X2, Excellon, IPC-356, pick-and-place, BOM, ODB++) |
| `crates/trace-step` | STEP part models to coloured triangle meshes (geometry via the `truck` crates) |
| `crates/trace-cli` | The `trace` command (a library too: the app's exe runs its commands) |
| `crates/trace-app` | The desktop app (egui) |

## Build

Install Rust from https://rustup.rs, then:

```
cargo build --release
target\release\trace.exe inspect path\to\board.PcbDoc     (Windows)
./target/release/trace inspect path/to/board.PcbDoc       (Linux, macOS)
```

The Windows release is one file, `trace-app-<version>.exe`: run without
arguments (or with a file) it opens the app; given a command it runs it as
`trace` would, writing to the console it was started from
(`trace-app-0.116.1.exe fem antenna dipole f=2.4`). The prompt may come
back before the output ends, as for any windowed program; in PowerShell
`& .\trace-app-0.116.1.exe ... | Out-Default`, or `start /wait` in cmd,
waits for it.

## Licence

GPL-3.0-or-later, the same licence family as KiCad. The Allegro reader is
based on the GPL Allegro importer in KiCad's pcbnew; credit to the KiCad
developers for working out the format.
