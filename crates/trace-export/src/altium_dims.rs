//! Linear dimensions as Altium's own: a text record of what is measured.
//! Altium draws the lines and works out the number itself.

use crate::altium::{delphi, mil, trim, Writer};
use trace_core::gauge::Gauge;
use trace_core::note::{Note, What};
use trace_core::select::{text_length, Units};
use trace_core::{LayerRef, Point};

type P = [f64; 2];

/// What a linear dimension measures: along `deg` (0 to 180) from `a` to
/// `b`, its line through `line` (mil).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Linear {
    deg: f64,
    pub(crate) a: P,
    pub(crate) b: P,
    line: P,
    units: Units,
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

impl Linear {
    pub(crate) fn of(n: &Note) -> Option<Linear> {
        let at = |p: &Point| [p.x.mil(), p.y.mil()];
        match &n.what {
            What::Dim {
                a,
                b,
                offset,
                units,
            } => {
                let (a, b) = (at(a), at(b));
                let d = [b[0] - a[0], b[1] - a[1]];
                let len = d[0].hypot(d[1]);
                let k = offset.mil() / len;
                (len > 1e-6).then(|| Linear {
                    deg: d[1].atan2(d[0]).to_degrees().rem_euclid(180.0),
                    a,
                    b,
                    line: [a[0] - d[1] * k, a[1] + d[0] * k],
                    units: *units,
                })
            }
            What::Gauge {
                kind: Gauge::Along(deg),
                points,
                units,
            } => match &points[..] {
                [a, b, c, ..] => Some(Linear {
                    deg: deg.rem_euclid(180.0),
                    a: at(a),
                    b: at(b),
                    line: at(c),
                    units: *units,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    fn along(&self) -> P {
        let (s, c) = self.deg.to_radians().sin_cos();
        [c, s]
    }

    /// How far the line lies to the left of the origin.
    fn off(&self) -> f64 {
        let u = self.along();
        dot(self.line, [-u[1], u[0]])
    }

    /// The same dimension, to a thousandth of a mil.
    pub(crate) fn same(&self, o: &Linear) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
        let at = |a: P, b: P| near(a[0], b[0]) && near(a[1], b[1]);
        let turn = (self.deg - o.deg).abs();
        turn.min(180.0 - turn) < 1e-6
            && self.units == o.units
            && at(self.a, o.a)
            && at(self.b, o.b)
            && near(self.off().abs(), o.off().abs())
    }

    /// How far apart two dimensions are, to pair an edited one with its
    /// record: those that measure the same length come first.
    pub(crate) fn apart(&self, o: &Linear) -> f64 {
        let d = |a: P, b: P| (a[0] - b[0]).hypot(a[1] - b[1]);
        let len = |l: &Linear| dot([l.b[0] - l.a[0], l.b[1] - l.a[1]], l.along()).abs();
        d(self.a, o.a) + d(self.b, o.b) + 100.0 * (len(self) - len(o)).abs().min(1e4)
    }
}

/// Whether a dimension can go as Altium's own.
pub(crate) fn fits(n: &Note) -> bool {
    let layer = matches!(
        n.layer,
        LayerRef::Copper(_)
            | LayerRef::TopSilk
            | LayerRef::BottomSilk
            | LayerRef::Mechanical(_)
            | LayerRef::Other(35..=38 | 55 | 73)
    );
    layer && n.height.0 > 0 && n.width.0 > 0 && Linear::of(n).is_some() && n.label().is_some()
}

/// A layer's name in a dimension's record.
pub(crate) fn layer_name(w: &Writer, l: &LayerRef) -> Option<&'static str> {
    match l {
        LayerRef::Other(55) => Some("DRILLGUIDE"),
        LayerRef::Other(73) => Some("DRILLDRAWING"),
        l => w.layer(l).map(|l| l.name),
    }
}

/// The record's fields that say where a dimension is and what it measures.
pub(crate) fn place(w: &Writer, n: &Note) -> Vec<(&'static str, String)> {
    let Some(l) = Linear::of(n) else {
        return Vec::new();
    };
    let pt = |p: P| Point {
        x: trace_core::Length::from_mil(p[0]),
        y: trace_core::Length::from_mil(p[1]),
    };
    let x = |p: P| w.xmil(pt(p).x);
    let y = |p: P| w.ymil(pt(p).y);
    let u = l.along();
    // The ends of the dimension line.
    let on = |p: P| {
        let k = dot([p[0] - l.line[0], p[1] - l.line[1]], u);
        [l.line[0] + u[0] * k, l.line[1] + u[1] * k]
    };
    let (p, q) = (on(l.a), on(l.b));
    let h = n.height.mil();
    let words = match n.label().map(|l| l.what) {
        Some(What::Text { text, .. }) => text,
        _ => String::new(),
    };
    // The number sits in the middle of the line, read from below or from
    // the right.
    let flip = if l.deg > 90.0 + 1e-6 { -1.0 } else { 1.0 };
    let turn = if flip < 0.0 { l.deg + 180.0 } else { l.deg };
    let t = [u[0] * flip, u[1] * flip];
    let back = text_length(&words, h) / 2.0;
    let down = h / 2.0 + n.width.mil();
    let mid = [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
    let text = [
        mid[0] - t[0] * back + t[1] * down,
        mid[1] - t[1] * back - t[0] * down,
    ];
    let end = [
        text[0] + t[0] * 2.0 * back - t[1] * h,
        text[1] + t[1] * 2.0 * back + t[0] * h,
    ];
    let all = [l.a, l.b, p, q, text, end];
    let far = |k: usize, s: f64| all.iter().map(|p| p[k] * s).fold(f64::MIN, f64::max) * s;
    let (lo, hi) = (
        [far(0, -1.0) - 5.0, far(1, -1.0) - 5.0],
        [far(0, 1.0) + 5.0, far(1, 1.0) + 5.0],
    );
    vec![
        ("LX", x(lo)),
        ("LY", y(lo)),
        ("HX", x(hi)),
        ("HY", y(hi)),
        ("X1", x(p)),
        ("Y1", y(p)),
        ("X2", x(q)),
        ("Y2", y(q)),
        ("TEXTX", x(mid)),
        ("TEXTY", y(mid)),
        ("REFERENCE0POINTX", x(l.a)),
        ("REFERENCE0POINTY", y(l.a)),
        ("REFERENCE1POINTX", x(l.b)),
        ("REFERENCE1POINTY", y(l.b)),
        ("TEXT1X", x(text)),
        ("TEXT1Y", y(text)),
        ("TEXT1ANGLE", delphi(turn.rem_euclid(360.0))),
        ("ANGLE", delphi(l.deg)),
    ]
}

/// The fields that say how the number reads.
pub(crate) fn units(n: &Note) -> Vec<(&'static str, String)> {
    let Some(l) = Linear::of(n) else {
        return Vec::new();
    };
    let unit = match l.units {
        Units::Mil => "Mils",
        Units::Mm => "Millimeters",
        Units::Inch => "Inches",
    };
    vec![
        ("TEXTDIMENSIONUNIT", unit.into()),
        ("TEXTPRECISION", l.units.places().to_string()),
        ("TEXTSUFFIX", format!(" {}", l.units.label())),
    ]
}

/// The fields that say how big the text is.
pub(crate) fn sizes(n: &Note) -> Vec<(&'static str, String)> {
    vec![
        ("TEXTHEIGHT", mil(n.height)),
        ("TEXTWIDTH", mil(n.width)),
        ("TEXTLINEWIDTH", mil(n.width)),
        ("USETTFONTS", "FALSE".into()),
    ]
}

/// A reference point tied to no object.
pub(crate) fn loose(k: usize) -> [(String, String); 4] {
    [
        (format!("REFERENCE{k}PRIM"), "-1".into()),
        (format!("REFERENCE{k}OBJECTID"), "-1".into()),
        (format!("REFERENCE{k}OBJECTSTRING"), "NoObject".into()),
        (format!("REFERENCE{k}ANCHOR"), "-1".into()),
    ]
}

/// A new dimension's record, its fields in Altium's order.
pub(crate) fn record(w: &Writer, n: &Note) -> Option<Vec<(String, String)>> {
    if !fits(n) {
        return None;
    }
    let layer = layer_name(w, &n.layer)?;
    let size = |k: f64| format!("{}mil", trim(n.height.mil() * k, 4));
    let line = mil(n.width);
    let mut all: Vec<(&str, String)> = Vec::new();
    all.extend(place(w, n));
    all.extend(units(n));
    all.extend(sizes(n));
    let own = |k: &str| all.iter().find(|f| f.0 == k).map(|f| f.1.clone());
    // `key=value`, or a key alone whose value is this dimension's.
    const ORDER: &str = "SELECTION=FALSE|LAYER|LOCKED=FALSE|POLYGONOUTLINE=FALSE|USERROUTED=TRUE\
|KEEPOUT=FALSE|UNIONINDEX=0|PRIMITIVELOCK=TRUE|DIMENSIONLAYER|DIMENSIONLOCKED=FALSE|OBJECTID=13\
|DIMENSIONKIND=1|DRCERROR=FALSE|VINDEXFORSAVE=0|LX|LY|HX|HY|X1|Y1|X2|Y2|TEXTX|TEXTY|HEIGHT\
|LINEWIDTH|TEXTHEIGHT|TEXTWIDTH|FONT=DEFAULT|STYLE=None|TEXTLINEWIDTH|TEXTPOSITION=Auto\
|TEXTGAP=10mil|TEXTFORMAT=10|TEXTDIMENSIONUNIT|TEXTPRECISION|TEXTPREFIX=|TEXTSUFFIX\
|TEXTPREFIXUNIV=|TEXTSUFFIXUNIV=|ARROWSIZE|ARROWLINEWIDTH|ARROWLENGTH|ARROWPOSITION=Inside\
|EXTENSIONOFFSET=10mil|EXTENSIONLINEWIDTH|EXTENSIONPICKGAP=10mil|REFERENCES_COUNT=2\
|REFERENCE0PRIM=-1|REFERENCE0OBJECTID=-1|REFERENCE0OBJECTSTRING=NoObject|REFERENCE0POINTX\
|REFERENCE0POINTY|REFERENCE0ANCHOR=-1|REFERENCE1PRIM=-1|REFERENCE1OBJECTID=-1\
|REFERENCE1OBJECTSTRING=NoObject|REFERENCE1POINTX|REFERENCE1POINTY|REFERENCE1ANCHOR=-1|TEXT1X\
|TEXT1Y|TEXT1ANGLE|TEXT1MIRROR|USETTFONTS|BOLD=FALSE|ITALIC=FALSE|FONTNAME=Arial|ANGLE";
    let fields = ORDER.split('|').map(|f| {
        if let Some((k, v)) = f.split_once('=') {
            return (k.to_string(), v.to_string());
        }
        let v = match f {
            "LAYER" | "DIMENSIONLAYER" => layer.to_string(),
            "HEIGHT" | "LINEWIDTH" | "ARROWLINEWIDTH" | "EXTENSIONLINEWIDTH" => line.clone(),
            "ARROWSIZE" => size(1.0),
            "ARROWLENGTH" => size(5.0 / 3.0),
            "TEXT1MIRROR" => if n.mirror { "TRUE" } else { "FALSE" }.into(),
            _ => own(f).unwrap_or_default(),
        };
        (f.to_string(), v)
    });
    Some(fields.collect())
}
