"""Run by ADS's Python: `draw` makes the workspace, `solve` runs Momentum."""
import os
import sys
import traceback

#DATA#

LIB = NAME + "_lib"
SUBST = "board"
CONDUCTOR = "TraceCopper"
DIELECTRIC = "TraceLaminate"


def names(o, *words):
    """What there is, when something is not where it was thought to be."""
    for n in dir(o):
        if any(w in n.lower() for w in words):
            d = getattr(getattr(o, n, None), "__doc__", None) or ""
            print("    ", n, " ".join(d.split())[:240])


def materials(where):
    """Copper and the laminate, as the library's own materials."""
    s = LAMINATE
    (where / "materials.matdb").write_text(f"""<!DOCTYPE Materials>
<Materials>
  <Conductors>
    <Conductor name="{CONDUCTOR}" parmtype="1" real="5.8e7 Siemens/m" imag="" mur_real="1" mur_imag=""/>
  </Conductors>
  <Dielectrics>
    <Dielectric name="{DIELECTRIC}" er_real="{s['er']}" er_imag="" er_loss="{s['tand']}" loss_type="1" valuefreq="{MIDDLE} GHz" lowfreq="1 KHz" highfreq="1 THz" mur_real="1" mur_imag=""/>
  </Dielectrics>
</Materials>
""", encoding="utf-8")


def substrate(library):
    """From below: a plane, laminate, copper, laminate, a plane; or, for
    microstrip, a plane, laminate, copper, and air."""
    from keysight.ads import de, subst
    mm = subst.Unit.MILLIMETER
    s = LAMINATE
    b = subst.create_substrate(library, SUBST)
    low = b.interfaces[0]
    low.convert_to_cover()
    low.material_name = CONDUCTOR
    low.thickness_expr, low.thickness_unit = str(s["t"]), mm
    below = b.materials[0]
    gap = (s["h"] - s["t"]) / 2 if s["strip"] else s["h"]
    below.material_name = DIELECTRIC
    below.thickness_expr, below.thickness_unit = f"{gap:.6f}", mm
    if s["strip"]:
        above = b.materials[b.top_material_index]
        high = b.interfaces[len(b.interfaces) - 1]
        high.convert_to_cover()
        high.material_name = CONDUCTOR
        high.thickness_expr, high.thickness_unit = str(s["t"]), mm
        above.material_name = DIELECTRIC
        above.thickness_expr, above.thickness_unit = f"{gap:.6f}", mm
    line = b.insert_layer(1, de.ProcessRole.CONDUCTOR)
    line.layer_number = 1
    line.material_name = CONDUCTOR
    line.thickness_expr, line.thickness_unit = str(s["t"]), mm
    line.sheet = False
    line.expand = True
    line.is_above = True
    b.save_substrate()
    for i, m in enumerate(b.materials):
        print(f"  material {i}: {m.material_name} {m.thickness_expr}")
    for i, m in enumerate(b.interfaces):
        print(f"  interface {i}: cover {m.is_cover}")


def draw(home):
    from pathlib import Path
    from keysight.ads import de, emtools
    from keysight.ads.de import db_uu
    try:
        import shutil
        home = Path(home)
        wrk = home / f"{NAME}_wrk"
        if wrk.exists():
            shutil.rmtree(wrk)
        de.create_workspace(str(wrk))
        w = de.open_workspace(str(wrk))
        library = de.create_new_library(LIB, str(wrk / LIB))
        library.setup_schematic_tech()
        library.create_layout_tech_std_ads("millimeter", 10000, False)
        w.add_library(LIB, str(wrk / LIB), mode=de.LibraryMode.SHARED)
        materials(wrk / LIB)
        layout = db_uu.create_layout(f"{LIB}:{NAME}:layout")
        try:
            copper = layout.create_layer_id("cond").create_layer_id_from_library(library, "cond", "drawing")
            for m in METAL:
                layout.add_polygon(copper, [tuple(p) for p in m])
            for i, (x, y, angle) in enumerate(PORTS):
                n = f"P{i + 1}"
                term = layout.add_term(layout.find_or_add_net(n), n)
                layout.add_pin(term, layout.add_dot(copper, (x, y)), angle=float(angle))
            layout.save_design()
        except Exception:
            names(layout, "add_", "create_layer")
            raise
        print(f"  layout: {len(METAL)} pieces of copper, {len(PORTS)} ports")
        try:
            substrate(library)
        except Exception:
            from keysight.ads import subst
            names(subst.Substrate, "")
            names(subst.LayerItem, "")
            names(subst.InterfaceItem, "")
            raise
        view = (LIB, NAME, "rfprosetup")
        try:
            emtools.create_empro_view(view, "rfpro", (LIB, NAME, "layout"), (LIB, SUBST + ".subst"))
            from keysight.ads.de import ael
            extra = wrk / "simulation" / LIB / NAME / "rfprosetup" / "extra" / "0"
            extra.mkdir(parents=True, exist_ok=True)
            ael.emIfcApply_generateOaExtraInput(str(extra), LIB, NAME, "layout", LIB, SUBST + ".subst")
        except Exception:
            names(emtools, "")
            raise
        de.close_workspace()
        return "ok"
    except Exception:
        return traceback.format_exc()


def solve(home):
    import traceback
    from pathlib import Path
    told = []
    try:
        import empro
        import empro.toolkit
        import empro.toolkit.analysis
        import empro.toolkit.simulation
        import keysight.edatoolbox.ads as ads
        import keysight.edatoolbox.xxpro as xxpro
        wrk = Path(home) / f"{NAME}_wrk"
        xxpro.use_workspace(str(wrk))
        xxpro.load_pro_view(ads.LibraryCellView(library=LIB, cell=NAME, view="rfprosetup"))
        project = empro.activeProject
        project.saveActiveProject()
        with project:
            for c in project.layout.components:
                c.cellRole = empro.geometry.Component.LAYOUT
            project.layout.reExtractNets()
        project.saveActiveProject()
        a = empro.analysis.Analysis()
        a.name = "Momentum"
        a.analysisType = empro.analysis.Analysis.EMFUAnalysisType
        make = empro.toolkit.analysis.createPortFromPins
        for i in range(len(PORTS)):
            n, port, why = f"P{i + 1}", None, []
            # The other end is the plane.
            for back in ([], ["Reference Pin On Cover"], None):
                try:
                    port = make([n]) if back is None else make([n], back)
                    if i == 0:
                        told.append(f"port {n}: back through {back}")
                    break
                except Exception as e:
                    why.append(f"{back}: {e!r}")
            if port is None:
                raise RuntimeError(f"port {n}: {why}; {make.__doc__}")
            port.name = n
            port.referenceImpedance = empro.core.Expression(float(Z0))
            for kind in ("TML", "Auto"):
                try:
                    port.feedType = kind
                    break
                except Exception as e:
                    told.append(f"port {n}, {kind}: {e!r}")
            if i == 0:
                told.append(f"port {n}: feed {port.feedType}")
            a.ports.append(port)
        o = a.simulationSettings
        o.setPresetByName("Momentum Microwave")
        plans = o.femFrequencyPlanList()
        plans.clear()
        p = empro.simulation.FrequencyPlan()
        try:
            p.computeType, p.sweepType = "Simulated", "Adaptive"
            p.nearFieldType, p.farFieldType = "NoNearFields", "NoFarFields"
        except Exception:
            p.type, p.enabled = "Adaptive", True
        p.startFrequency = empro.core.Expression(f"{BAND[0]} GHz")
        p.stopFrequency = empro.core.Expression(f"{BAND[1]} GHz")
        p.numberOfFrequencyPoints = 100
        p.samplePointsLimit = 100
        plans.append(p)
        o.saveFieldsFor = "NoFrequencies"
        o.farFieldEnabled = False
        o.adaptiveFpMaxSamples = 100
        m = o.momMeshSettings
        m.meshGranularity = empro.core.Expression("30 cpw")
        for kind in ("Automatic", "Auto", "On"):
            try:
                m.edgeMesh = kind
                break
            except Exception as e:
                told.append(f"edge mesh {kind}: {e!r}")
        project.analyses.append(a)
        project.saveActiveProject()
        a = project.analyses[-1]
        empro.gui.processEvents()
        empro.toolkit.analysis.runAnalysis(a)
        project.simulations.isQueueHeld = False
        sim = project.simulations[-1]
        empro.toolkit.simulation.wait(sim)
        told.append(f"simulation: {getattr(sim, 'status', '')}")
        r = empro.analysis.CircuitResults(a)
        told.append(f"{len(list(r.frequencies()))} frequencies")
        r.write(str(Path(home) / f"ADS_{NAME}" / f"{NAME}.s{len(PORTS)}p"), "touchstone", 17)
        project.saveActiveProject()
        return "ok\n" + "\n".join(told)
    except Exception:
        return "\n".join([*told, traceback.format_exc()])


if __name__ == "__main__":
    import keysight.edatoolbox.multi_python as multi
    import trace_em
    step, home = sys.argv[1:3]
    with (multi.ads_context() if step == "draw" else multi.xxpro_context()) as other:
        answer = other.call(getattr(trace_em, step), args=[home])
    print(answer)
    sys.exit(0 if str(answer).startswith("ok") else 1)
