//! Prints the stack-up and the differential pairs of each `.brd` given.
fn main() {
    for p in std::env::args().skip(1) {
        let b = match trace_allegro::read_brd(&p) {
            Ok(b) => b,
            Err(e) => {
                println!("{p}: ERROR {e}");
                continue;
            }
        };
        println!("{p}: {:.2} mil", b.stackup.total_thickness().mil());
        for l in &b.stackup.layers {
            println!(
                "  {:24} {:?} {:.2} mil Er {:?} Df {:?} {}",
                l.name,
                l.kind,
                l.thickness.mil(),
                l.dielectric_constant,
                l.loss_tangent,
                l.material.as_deref().unwrap_or("")
            );
        }
        println!("  {} pairs", b.diff_pairs.len());
        for d in &b.diff_pairs {
            println!("    {}: {} / {}", d.name, d.positive, d.negative);
        }
    }
}
