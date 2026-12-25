
- **New antenna: proximity-coupled patch** (`patch_proximity`). The feed line
  lies between two boards and couples to the patch above it, with a tuning stub
  for bandwidth. It starts from a design with S11 under -10 dB over 13%, checked
  with openEMS. The patch can also hang under a board of its own over an air
  gap (`er2=1`, `h3`).
- PIFA, slot and Vivaldi were all called "Monopole" in the antenna window.
- **Optimise this pad works beside fine tracks.** A pad with 5 mil tracks
  stopped with an error unless you allowed about 700,000 unknowns. The mesh no
  longer spends its cells on the ground pour's tiny edges and on every via's
  clearance; it now needs about 400,000, and the limit rises to that by itself.
- **Each pad design solves nearly twice as fast**: four frequencies are solved
  and the rest of the curve follows from them (within 0.2 dB below -10 dB).

