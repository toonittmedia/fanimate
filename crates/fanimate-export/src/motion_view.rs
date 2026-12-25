//! The two pictures that show a movement to something that cannot watch it:
//! an onion picture (several frames in one, earlier ones blue and later ones
//! orange) and motion trails (the path a point takes, a dot for every frame).

use std::collections::HashSet;

use fanimate_core::measure::{self, Mark};
use fanimate_core::scene::{Layer, LayerId, LayerKind};
use fanimate_core::{Color, Document, MaskRole, Vec2, camera_at};
use image::RgbaImage;
use serde_json::{Value, json};

/// The fewest and most frames of an onion picture.
pub const ONION_FRAMES: std::ops::RangeInclusive<usize> = 3..=7;
/// The longest stretch of frames one trail covers.
const MAX_TRAIL_FRAMES: i32 = 600;

const EARLIER: [u8; 3] = [30, 100, 255];
const LATER: [u8; 3] = [255, 115, 0];
const INK: [u8; 3] = [32, 32, 32];

const TRAIL_COLOURS: [(&str, [u8; 3]); 8] = [
    ("red", [220, 30, 30]),
    ("green", [0, 140, 50]),
    ("purple", [130, 40, 200]),
    ("cyan", [0, 140, 170]),
    ("magenta", [215, 0, 135]),
    ("brown", [135, 80, 20]),
    ("black", [15, 15, 15]),
    ("olive", [120, 120, 0]),
];

// ----------------------------------------------------------------------------
// Onion

/// The documents an onion picture is drawn from.
pub struct Split {
    /// Everything that is not ghosted.
    pub backdrop: Document,
    /// The ghosted layers alone, on nothing.
    pub ghosted: Document,
}

fn moving(layer: &Layer) -> bool {
    layer.is_animated() || layer.kind.children().is_some_and(|c| c.iter().any(moving))
}

/// Split a document into what is ghosted and what stays still. `layers` names
/// the ghosted ones; without it, the top layers that are animated (all of them
/// when none is).
pub fn split(doc: &Document, layers: Option<&[u32]>) -> Result<Split, String> {
    let chosen: HashSet<LayerId> = match layers {
        Some(ids) if !ids.is_empty() => ids
            .iter()
            .map(|&id| find(doc, id).map(|_| LayerId(id)))
            .collect::<Result<_, _>>()?,
        _ => {
            let animated: HashSet<LayerId> = doc.layers.iter().filter(|l| moving(l)).map(|l| l.id).collect();
            if animated.is_empty() {
                doc.layers.iter().map(|l| l.id).collect()
            } else {
                animated
            }
        }
    };
    let mut backdrop = doc.clone();
    let mut ghosted = doc.clone();
    ghosted.background = Color::TRANSPARENT;
    hide(&mut backdrop.layers, &chosen, false);
    hide(&mut ghosted.layers, &chosen, true);
    Ok(Split { backdrop, ghosted })
}

fn holds(layer: &Layer, chosen: &HashSet<LayerId>) -> bool {
    chosen.contains(&layer.id)
        || layer
            .kind
            .children()
            .is_some_and(|c| c.iter().any(|l| holds(l, chosen)))
}

/// With `keep`, hide everything but the chosen layers, what they hold and what
/// holds them; without it, hide the chosen ones.
fn hide(layers: &mut [Layer], chosen: &HashSet<LayerId>, keep: bool) {
    for layer in layers {
        if chosen.contains(&layer.id) {
            if !keep {
                layer.visible = false;
            }
            continue;
        }
        let inside = holds(layer, chosen);
        // a mask is part of how the chosen layers beside it look
        if keep && !inside && layer.composite.mask == MaskRole::None {
            layer.visible = false;
        }
        if inside {
            match &mut layer.kind {
                LayerKind::Group { children }
                | LayerKind::Switch { children, .. }
                | LayerKind::Bone { children, .. } => hide(children, chosen, keep),
                _ => {}
            }
        }
    }
}

/// Lay the ghosts and the current frame over the backdrop. `ghosts` come with
/// their frame, `current` with its own.
pub fn onion(
    mut backdrop: RgbaImage,
    mut ghosts: Vec<(i32, RgbaImage)>,
    current: (i32, RgbaImage),
) -> RgbaImage {
    // fade what stays still, so the ghosts read against it
    for p in backdrop.pixels_mut() {
        for c in 0..3 {
            p[c] = (u32::from(p[c]) * 2 / 3 + 255 / 3) as u8;
        }
    }
    // the farthest first, and fainter the farther from the current frame
    ghosts.sort_by_key(|(frame, _)| std::cmp::Reverse((frame - current.0).abs()));
    let count = ghosts.len();
    for (i, (frame, picture)) in ghosts.iter().enumerate() {
        let near = count - i;
        let strength = (0.7 - 0.1 * (near.saturating_sub(1) / 2) as f32).max(0.35);
        let tint = if *frame < current.0 { EARLIER } else { LATER };
        for (to, from) in backdrop.pixels_mut().zip(picture.pixels()) {
            let a = f32::from(from[3]) / 255.0 * strength;
            if a > 0.0 {
                for c in 0..3 {
                    let ghost = 0.3 * f32::from(from[c]) + 0.7 * f32::from(tint[c]);
                    to[c] = (f32::from(to[c]) * (1.0 - a) + ghost * a).round() as u8;
                }
            }
        }
    }
    for (to, from) in backdrop.pixels_mut().zip(current.1.pixels()) {
        let a = u32::from(from[3]);
        for c in 0..3 {
            to[c] = ((u32::from(from[c]) * a + u32::from(to[c]) * (255 - a) + 127) / 255) as u8;
        }
    }
    backdrop
}

/// The colour of a frame's label on an onion picture.
pub fn onion_colour(frame: i32, current: i32) -> [u8; 3] {
    match frame.cmp(&current) {
        std::cmp::Ordering::Less => EARLIER,
        std::cmp::Ordering::Equal => INK,
        std::cmp::Ordering::Greater => LATER,
    }
}

// ----------------------------------------------------------------------------
// Trails

/// The path one point takes.
pub struct Trail {
    pub name: String,
    colour: usize,
    /// Per frame: where it is in the picture's space, in canvas pixels
    /// (the camera's move is in it).
    points: Vec<(i32, Vec2)>,
}

fn find(doc: &Document, id: u32) -> Result<&Layer, String> {
    doc.find(LayerId(id))
        .ok_or_else(|| format!("there is no layer {id}"))
}

/// A point of a layer or of one of its bones.
enum Followed {
    Pivot,
    Bone(Mark),
}

/// The trails of `layers` over `first..=last`. A bone layer gives its hips,
/// head, hands and feet, or the tips of `bones`; any other layer its pivot.
pub fn trails(
    doc: &Document,
    layers: &[u32],
    bones: Option<&[u32]>,
    first: i32,
    last: i32,
) -> Result<Vec<Trail>, String> {
    if last - first >= MAX_TRAIL_FRAMES {
        return Err(format!(
            "a trail covers at most {MAX_TRAIL_FRAMES} frames: give \"frames\""
        ));
    }
    let mut followed = Vec::new();
    for &id in layers {
        let layer = find(doc, id)?;
        let LayerKind::Bone { skeleton, .. } = &layer.kind else {
            followed.push((LayerId(id), layer.name.clone(), Followed::Pivot));
            continue;
        };
        let marks = match bones {
            Some(ids) if !ids.is_empty() => ids
                .iter()
                .map(|&bone| {
                    skeleton
                        .index_of(bone)
                        .map(|bone| Mark { bone, tip: true })
                        .ok_or_else(|| format!("layer {id} has no bone {bone}"))
                })
                .collect::<Result<_, _>>()?,
            _ => measure::key_marks(skeleton),
        };
        for mark in marks {
            let name = &skeleton.bones[mark.bone].name;
            let name = if mark.tip {
                format!("tip of {name}")
            } else {
                format!("joint of {name}")
            };
            followed.push((LayerId(id), name, Followed::Bone(mark)));
        }
    }
    let mut out: Vec<Trail> = followed
        .iter()
        .enumerate()
        .map(|(i, (_, name, _))| Trail {
            name: name.clone(),
            colour: i % TRAIL_COLOURS.len(),
            points: Vec::new(),
        })
        .collect();
    for frame in first..=last {
        let at = frame as f32;
        let camera = camera_at(doc, at);
        let mut rig: Option<(LayerId, Vec<(Vec2, Vec2)>)> = None;
        for (trail, (id, _, what)) in out.iter_mut().zip(&followed) {
            let point = match what {
                Followed::Pivot => measure::world_of(doc, *id, at).and_then(|world| {
                    Some(world.transform_point2(doc.find(*id)?.transform.sample(at).pivot))
                }),
                Followed::Bone(mark) => {
                    if rig.as_ref().is_none_or(|r| r.0 != *id) {
                        rig = measure::bone_points(doc, *id, at).map(|p| (*id, p));
                    }
                    rig.as_ref()
                        .and_then(|r| r.1.get(mark.bone))
                        .map(|p| if mark.tip { p.1 } else { p.0 })
                }
            };
            if let Some(point) = point {
                let point = camera.map_or(point, |c| c.transform_point2(point));
                trail.points.push((frame, point));
            }
        }
    }
    Ok(out)
}

/// Which colour each trail is, for the answer.
pub fn legend(trails: &[Trail]) -> Value {
    trails
        .iter()
        .map(|t| json!({"name": t.name, "colour": TRAIL_COLOURS[t.colour].0}))
        .collect()
}

/// Draw trails over a cell of the sheet. `place` takes canvas pixels to the
/// cell's pixels. Numbers are written along the way, where there is room.
pub fn draw(cell: &mut RgbaImage, trails: &[Trail], place: impl Fn(Vec2) -> Vec2) {
    let mut labels: Vec<(i32, i32, i32, i32)> = Vec::new();
    for trail in trails {
        let colour = TRAIL_COLOURS[trail.colour].1;
        let points: Vec<(i32, Vec2)> = trail.points.iter().map(|&(f, p)| (f, place(p))).collect();
        for pair in points.windows(2) {
            line(cell, pair[0].1, pair[1].1, colour);
        }
        let count = points.len();
        let every = [1, 2, 3, 4, 6, 8, 12, 24, 48, 96]
            .into_iter()
            .find(|n| count.div_ceil(*n) <= 9)
            .unwrap_or(120);
        for (i, &(_, p)) in points.iter().enumerate() {
            let numbered = i % every == 0;
            if numbered {
                disc(cell, p, 4.5, [255, 255, 255]);
                disc(cell, p, 3.5, colour);
            } else {
                disc(cell, p, 2.2, colour);
            }
        }
        for &(frame, p) in points.iter().step_by(every) {
            let (w, h) = label_size(frame, 2);
            let (x, y) = (p.x.round() as i32 + 5, p.y.round() as i32 - h - 3);
            let clear = labels
                .iter()
                .all(|&(a, b, c, d)| x + w <= a || x >= a + c || y + h <= b || y >= b + d);
            if clear {
                labels.push((x, y, w, h));
                label(cell, (x, y), frame, 2, colour);
            }
        }
    }
}

fn put(cell: &mut RgbaImage, x: i32, y: i32, colour: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as u32) < cell.width() && (y as u32) < cell.height() {
        cell.put_pixel(
            x as u32,
            y as u32,
            image::Rgba([colour[0], colour[1], colour[2], 255]),
        );
    }
}

fn disc(cell: &mut RgbaImage, at: Vec2, radius: f32, colour: [u8; 3]) {
    // a point far off the picture is not walked over
    if !at.is_finite() || at.x.abs() > 1e5 || at.y.abs() > 1e5 {
        return;
    }
    let r = radius.ceil() as i32;
    let (cx, cy) = (at.x.round() as i32, at.y.round() as i32);
    for y in -r..=r {
        for x in -r..=r {
            if ((x * x + y * y) as f32) <= radius * radius {
                put(cell, cx + x, cy + y, colour);
            }
        }
    }
}

fn line(cell: &mut RgbaImage, from: Vec2, to: Vec2, colour: [u8; 3]) {
    let steps = from.distance(to);
    if !steps.is_finite() || steps > 2e4 {
        return;
    }
    for i in 0..=steps.ceil() as u32 {
        disc(cell, from.lerp(to, i as f32 / steps.ceil().max(1.0)), 1.0, colour);
    }
}

/// The digits 0 to 9, three dots wide and five high, one row per 3 bits.
const DIGITS: [u16; 10] = [
    0b111_101_101_101_111,
    0b010_110_010_010_111,
    0b111_001_111_100_111,
    0b111_001_111_001_111,
    0b101_101_111_001_001,
    0b111_100_111_001_111,
    0b111_100_111_101_111,
    0b111_001_010_010_010,
    0b111_101_111_101_111,
    0b111_101_111_001_111,
];

fn label_size(frame: i32, dot: i32) -> (i32, i32) {
    ((frame.to_string().len() as i32 * 4 + 1) * dot, 7 * dot)
}

/// Write a frame's number, white on a plate, `dot` pixels to a dot.
pub fn label(cell: &mut RgbaImage, at: (i32, i32), frame: i32, dot: i32, plate: [u8; 3]) {
    let (width, height) = label_size(frame, dot);
    for y in 0..height {
        for x in 0..width {
            put(cell, at.0 + x, at.1 + y, plate);
        }
    }
    for (i, c) in frame.to_string().bytes().enumerate() {
        let bits = DIGITS[usize::from(c.wrapping_sub(b'0')).min(9)];
        for row in 0..5 {
            for column in 0..3 {
                if bits >> (14 - (row * 3 + column)) & 1 == 1 {
                    for y in 0..dot {
                        for x in 0..dot {
                            put(
                                cell,
                                at.0 + (i as i32 * 4 + 1 + column) * dot + x,
                                at.1 + (row + 1) * dot + y,
                                [255; 3],
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Write a short text of digits, `.`, `s` and spaces on a plate, as
/// [`label`] writes a number. Other characters are left blank.
pub fn label_text(cell: &mut RgbaImage, at: (i32, i32), text: &str, dot: i32, plate: [u8; 3]) {
    let width = (text.chars().count() as i32 * 4 + 1) * dot;
    for y in 0..7 * dot {
        for x in 0..width {
            put(cell, at.0 + x, at.1 + y, plate);
        }
    }
    for (i, c) in text.chars().enumerate() {
        let bits: u16 = match c {
            '0'..='9' => DIGITS[c as usize - '0' as usize],
            '.' => 0b000_000_000_000_010,
            's' => 0b000_011_100_001_110,
            _ => 0,
        };
        for row in 0..5 {
            for column in 0..3 {
                if bits >> (14 - (row * 3 + column)) & 1 == 1 {
                    for y in 0..dot {
                        for x in 0..dot {
                            put(
                                cell,
                                at.0 + (i as i32 * 4 + 1 + column) * dot + x,
                                at.1 + (row + 1) * dot + y,
                                [255; 3],
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgba: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(1, 1, image::Rgba(rgba))
    }

    #[test]
    fn earlier_ghosts_are_blue_later_orange_and_the_current_frame_is_itself() {
        let white = solid([255; 4]);
        let ghost = solid([128, 128, 128, 255]);
        let nothing = solid([0; 4]);
        let at = |frame| {
            onion(white.clone(), vec![(frame, ghost.clone())], (5, nothing.clone()))
                .get_pixel(0, 0)
                .0
        };
        let (before, after) = (at(1), at(9));
        assert!(before[2] > before[0], "blue: {before:?}");
        assert!(after[0] > after[2], "orange: {after:?}");
        let top = onion(white.clone(), vec![(1, ghost)], (5, solid([9, 200, 9, 255])));
        assert_eq!(top.get_pixel(0, 0).0, [9, 200, 9, 255]);
    }

    #[test]
    fn only_animated_layers_are_ghosted_unless_named() {
        let doc = fanimate_core::samples::hello();
        let shown = |d: &Document| d.layers.iter().filter(|l| l.visible).count();
        let named = doc.layers[0].id.0;
        let split_of = split(&doc, Some(&[named])).unwrap();
        assert_eq!(shown(&split_of.ghosted), 1);
        assert_eq!(shown(&split_of.backdrop), shown(&doc) - 1);
        assert_eq!(split_of.ghosted.background, Color::TRANSPARENT);
        assert!(split(&doc, Some(&[9999])).is_err());
        let auto = split(&doc, None).unwrap();
        assert!(shown(&auto.ghosted) > 0);
    }
}
