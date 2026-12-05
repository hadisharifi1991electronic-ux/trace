
- **Schematic redraw** (`redraw SHEET...` or `redraw *` in a `trace schedit`
  script): each sheet is drawn again the way TI's reference sheets are.
  Every IC gets its resistors, capacitors and inductors wired straight to
  its pins: input caps and enable dividers beside the input, switch node →
  inductor → output caps → bead in one row, feedback dividers and pull-ups
  at their pins, connectors with their matching networks in line. Rails are
  told by name (12P0V, 1P8V, VIN, VCC...), circuits are packed inside the
  frame, and the sheet's connections are checked before and after: if any
  net would change, the sheet is left as it was.

