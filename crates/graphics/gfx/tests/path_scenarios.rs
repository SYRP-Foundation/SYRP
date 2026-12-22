// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B6: Syrp can run every step of the path parity scenarios.
//!
//! The scenarios hold inputs only, so this checks that each outline exists, is finite and does not
//! change shape with the scale. Set `SYRP_PATH_DUMP` to a directory to write the outlines there.

use std::fmt::Write as _;

use serde_json::{Value, json};
use syrp_geom::{AffineTransform, Line, Point, Rect};
use syrp_gfx::{
    Arrowhead, PathExt, PathQuery, RectCorners, stroke_to_path, stroke_with_arrowheads,
};
use syrp_gfx_api::{Cap, Join, Path, Stroke};

const SHAPES: &str = include_str!("../../../../parity/scenarios/gfx/paths/shapes.json");
const STROKES: &str = include_str!("../../../../parity/scenarios/gfx/paths/strokes.json");

fn build(calls: &Value) -> Path {
    let mut path = Path::new();
    for call in calls.as_array().unwrap() {
        let args = call["args"].as_array().unwrap();
        let numbers: Vec<f32> = args
            .iter()
            .filter_map(Value::as_f64)
            .map(|v| v as f32)
            .collect();
        let flags: Vec<bool> = args.iter().filter_map(Value::as_bool).collect();
        add(&mut path, call["call"].as_str().unwrap(), &numbers, &flags);
    }
    path
}

fn add(path: &mut Path, call: &str, n: &[f32], flags: &[bool]) {
    let p = |i: usize| Point::new(n[i], n[i + 1]);
    let area = || Rect::new(n[0], n[1], n[2], n[3]);
    let line = || Line::new(p(0), p(2));
    match call {
        "startNewSubPath" => path.move_to(n[0], n[1]),
        "lineTo" => path.line_to(n[0], n[1]),
        "quadraticTo" => path.quad_to(n[0], n[1], n[2], n[3]),
        "cubicTo" => path.cubic_to(n[0], n[1], n[2], n[3], n[4], n[5]),
        "closeSubPath" => path.close(),
        "addRectangle" => path.add_rectangle(area()),
        "addRoundedRectangle" => {
            let all = [
                RectCorners::TOP_LEFT,
                RectCorners::TOP_RIGHT,
                RectCorners::BOTTOM_LEFT,
                RectCorners::BOTTOM_RIGHT,
            ];
            let mut corners = RectCorners::NONE;
            for (i, corner) in all.into_iter().enumerate() {
                if flags.get(i).copied().unwrap_or(true) {
                    corners = corners | corner;
                }
            }
            let height = n.get(5).copied().unwrap_or(n[4]);
            path.add_rounded_rectangle_corners(area(), n[4], height, corners);
        }
        "addEllipse" => path.add_ellipse(area()),
        "addArc" => path.add_arc(area(), n[4], n[5], flags[0]),
        "addCentredArc" => {
            path.add_centred_arc(p(0), n[2], n[3], n[4], n[5], n[6], flags[0]);
        }
        "addPieSegment" => path.add_pie_segment(area(), n[4], n[5], n[6]),
        "addTriangle" => path.add_triangle(p(0), p(2), p(4)),
        "addQuadrilateral" => path.add_quadrilateral(p(0), p(2), p(4), p(6)),
        "addPolygon" => path.add_polygon(p(0), n[2] as usize, n[3], n[4]),
        "addStar" => path.add_star(p(0), n[2] as usize, n[3], n[4], n[5]),
        "addLineSegment" => path.add_line_segment(line(), n[4]),
        "addArrow" => path.add_arrow(line(), n[4], n[5], n[6]),
        _ => panic!("unknown call {call}"),
    }
}

fn numbers(value: &Value) -> Vec<f32> {
    let list = value.as_array().unwrap();
    list.iter().map(|v| v.as_f64().unwrap() as f32).collect()
}

/// The outline that a stroke step describes, good enough to be drawn at `scale`.
fn outline(path: &Path, step: &Value, scale: f32) -> Path {
    let join = match step["joint"].as_str().unwrap() {
        "mitered" => Join::Miter,
        "curved" => Join::Round,
        "beveled" => Join::Bevel,
        other => panic!("unknown joint {other}"),
    };
    let cap = match step["cap"].as_str().unwrap() {
        "butt" => Cap::Butt,
        "square" => Cap::Square,
        "rounded" => Cap::Round,
        other => panic!("unknown cap {other}"),
    };
    let width = step["thickness"].as_f64().unwrap() as f32;
    let mut stroke = Stroke::new(width).with_join(join).with_cap(cap);
    if let Some(limit) = step["miter_limit"].as_f64() {
        stroke = stroke.with_miter_limit(limit as f32);
    }
    let (id, tolerance) = (AffineTransform::IDENTITY, 0.05 / scale);
    if step["arrowheads"].is_array() {
        let n = numbers(&step["arrowheads"]);
        let head = |i: usize| Arrowhead::new(n[i], n[i + 1]);
        return stroke_with_arrowheads(path, &stroke, head(0), head(2), &id, tolerance);
    }
    if step["dashes"].is_array() {
        let offset = step["dash_offset"].as_f64().unwrap_or(0.0) as f32;
        stroke = stroke.with_dashes(numbers(&step["dashes"]), offset);
    }
    stroke_to_path(path, &stroke, &id, tolerance)
}

/// One line of the dump per flattened line.
fn dump(path: &Path, scale: f64) -> String {
    let mut out = String::new();
    for s in path.flatten(&AffineTransform::scale(scale, scale), 0.05) {
        let (a, b) = (s.start(), s.end());
        let numbers = [a.x, a.y, b.x, b.y];
        assert!(numbers.iter().all(|v| v.is_finite()), "{s:?}");
        let [x1, y1, x2, y2] = numbers;
        writeln!(out, "{x1} {y1} {x2} {y2} {}", s.closes_sub_path()).unwrap();
    }
    out
}

/// Runs one scenario: `outlines` gives the name and the path of every step at a scale.
fn run(scenario: &str, outlines: impl Fn(&Value, f32) -> Vec<(String, Path)>) {
    let scenario: Value = serde_json::from_str(scenario).unwrap();
    let id = scenario["id"].as_str().unwrap();
    assert_eq!(scenario["tolerance"], json!("geometry"));
    let mut all = Vec::new();
    for scale in numbers(&scenario["scales"]) {
        let steps = outlines(&scenario, scale);
        if let Some(directory) = std::env::var_os("SYRP_PATH_DUMP") {
            let file = format!("{}@{scale}x.txt", id.replace('/', "_"));
            let text = steps.iter().fold(String::new(), |text, (name, path)| {
                text + "# " + name + "\n" + &dump(path, scale.into())
            });
            std::fs::write(std::path::Path::new(&directory).join(file), text).unwrap();
        }
        for (name, path) in &steps {
            assert!(!dump(path, scale.into()).is_empty(), "{id}: {name}");
        }
        all.push(steps);
    }
    for ((name, one), (_, two)) in all[0].iter().zip(&all[1]) {
        let (a, b) = (one.tight_bounds().unwrap(), two.tight_bounds().unwrap());
        let edges = |r: Rect<f32>| [r.x(), r.y(), r.right(), r.bottom()];
        for (x, y) in edges(a).into_iter().zip(edges(b)) {
            assert!((x - y).abs() <= 0.1, "{id}: {name}: {a:?} and {b:?}");
        }
    }
}

#[test]
fn b6_every_shape_scenario_runs() {
    run(SHAPES, |scenario, scale| {
        let mut steps = Vec::new();
        for shape in scenario["shapes"].as_array().unwrap() {
            let (name, path) = (shape["name"].as_str().unwrap(), build(&shape["calls"]));
            // Syrp adds nothing for these three; what JUCE does is what the scenario asks.
            let empty = [
                "polygon_one_side",
                "star_one_point",
                "line_segment_without_length",
            ];
            assert_eq!(path.is_empty(), empty.contains(&name), "{name}");
            if path.is_empty() {
                continue;
            }
            for step in scenario["each_shape_strokes"].as_array().unwrap() {
                let label = format!("{name} {}", step["name"].as_str().unwrap());
                steps.push((label, outline(&path, step, scale)));
            }
            steps.push((name.to_owned(), path));
        }
        steps
    });
}

#[test]
fn b6_every_stroke_scenario_runs() {
    run(STROKES, |scenario, scale| {
        let steps = scenario["strokes"].as_array().unwrap();
        let outline = |step: &Value| {
            let path = build(&scenario["paths"][step["path"].as_str().unwrap()]);
            let name = step["name"].as_str().unwrap().to_owned();
            (name, outline(&path, step, scale))
        };
        steps.iter().map(outline).collect()
    });
}
