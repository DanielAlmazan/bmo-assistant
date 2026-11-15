//! Minimal vector paths, convertible to SVG `d` strings.

/// One drawing command, in view-box coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    /// Start a new sub-path at `(x, y)`.
    Move(f64, f64),
    /// Straight line to `(x, y)`.
    Line(f64, f64),
    /// Quadratic curve: control point, then end point.
    Quad(f64, f64, f64, f64),
    /// Cubic curve: two control points, then end point.
    Cubic(f64, f64, f64, f64, f64, f64),
    /// Close the current sub-path.
    Close,
}

/// A path made of [`Segment`]s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path(pub Vec<Segment>);

impl Path {
    /// The SVG path data, formatted exactly like `web/face.js` does (one
    /// decimal, no separators between commands), so both faces can be
    /// compared string by string.
    pub fn to_svg(&self) -> String {
        let mut out = String::new();
        for segment in &self.0 {
            match *segment {
                Segment::Move(x, y) => push(&mut out, 'M', &[x, y]),
                Segment::Line(x, y) => push(&mut out, 'L', &[x, y]),
                Segment::Quad(a, b, x, y) => push(&mut out, 'Q', &[a, b, x, y]),
                Segment::Cubic(a, b, c, d, x, y) => push(&mut out, 'C', &[a, b, c, d, x, y]),
                Segment::Close => out.push('Z'),
            }
        }
        out
    }
}

fn push(out: &mut String, command: char, numbers: &[f64]) {
    out.push(command);
    for (i, n) in numbers.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&f1(*n));
    }
}

/// Format a number like JavaScript's `(Math.round(n * 10) / 10).toString()`.
///
/// `Math.round` rounds halves towards +∞ and `-0` prints as `0`; both
/// languages print the shortest round-trip form, so the strings match.
pub fn f1(n: f64) -> String {
    let rounded = (n * 10.0 + 0.5).floor() / 10.0;
    if rounded == 0.0 {
        return "0".to_string();
    }
    format!("{rounded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_like_javascript() {
        assert_eq!(f1(524.0), "524");
        assert_eq!(f1(576.25), "576.3");
        assert_eq!(f1(-2.25), "-2.2");
        assert_eq!(f1(-0.04), "0");
        assert_eq!(f1(0.1 + 0.2), "0.3");
    }

    #[test]
    fn paths_print_without_separators() {
        let path = Path(vec![
            Segment::Move(1.0, 2.0),
            Segment::Cubic(3.0, 4.5, 5.0, 6.0, 7.0, 8.0),
            Segment::Line(9.0, 10.0),
            Segment::Quad(1.0, 1.0, 2.0, 2.0),
            Segment::Close,
        ]);
        assert_eq!(path.to_svg(), "M1 2C3 4.5 5 6 7 8L9 10Q1 1 2 2Z");
    }
}
