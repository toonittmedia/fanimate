//! Learn mode: short guided lessons for people who have never animated.
//!
//! A lesson is a list of steps. Each step says what to do in the words the
//! menus and tools use, and most steps check the document to see whether it
//! has been done, so the lesson moves on by itself as the learner works. A
//! check only reads the document: lessons never edit a project, so they need
//! no undo step and no API call, and a learner's own work is never changed
//! behind their back. Steps that cannot be read from the document (turning
//! on onion skin, pressing play) are ticked off by the learner.
//!
//! The checks are generous on purpose. They look for the result, not for the
//! exact clicks that made it, so drawing the ball with the Ellipse tool or the
//! Freehand tool, or moving it with Transform Layer or by its points, both
//! count. The window that shows a lesson lives in the app (`learn.rs` there).

use fanimate_core::{Document, Frame, Interpolation, Layer, LayerKind, REST_FRAME, Shape, Vec2};

/// The lessons, in the order Learn mode offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LessonId {
    BouncingBall,
    ArmRig,
    Flipbook,
}

impl LessonId {
    pub const ALL: [LessonId; 3] = [Self::BouncingBall, Self::ArmRig, Self::Flipbook];

    /// The lesson's content.
    pub fn lesson(self) -> &'static Lesson {
        match self {
            Self::BouncingBall => &BOUNCING_BALL,
            Self::ArmRig => &ARM_RIG,
            Self::Flipbook => &FLIPBOOK,
        }
    }

    /// The lesson after this one, if any.
    pub fn next(self) -> Option<LessonId> {
        let i = Self::ALL.iter().position(|l| *l == self)?;
        Self::ALL.get(i + 1).copied()
    }
}

/// One lesson: a title, a line about what it teaches, and its steps.
#[derive(Debug)]
pub struct Lesson {
    pub title: &'static str,
    pub summary: &'static str,
    /// Roughly how long it takes, for the lesson list.
    pub minutes: u32,
    pub steps: &'static [Step],
}

/// One step of a lesson.
#[derive(Debug)]
pub struct Step {
    /// What the step achieves, in a few words.
    pub title: &'static str,
    /// How to do it, naming the tools and menus as the app shows them.
    pub how: &'static str,
    pub check: Check,
}

/// How a step knows it is done.
#[derive(Clone, Copy, Debug)]
pub enum Check {
    /// The learner says so (the step changes nothing in the document).
    Learner,
    /// The document shows it.
    Document(fn(&Document) -> bool),
}

impl Check {
    /// Whether the document shows the step done. Always false for a step
    /// the learner ticks off.
    pub fn passes(self, doc: &Document) -> bool {
        match self {
            Self::Learner => false,
            Self::Document(f) => f(doc),
        }
    }
}

/// Where a learner is in a lesson.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub lesson: LessonId,
    /// The step being worked on; equal to the number of steps once the
    /// lesson is finished.
    pub step: usize,
    /// The learner went back to read a step again: it stays shown, even if
    /// the document shows it done, until they move on themselves.
    reviewing: bool,
}

impl Progress {
    pub fn start(lesson: LessonId) -> Self {
        Self {
            lesson,
            step: 0,
            reviewing: false,
        }
    }

    pub fn steps(&self) -> &'static [Step] {
        self.lesson.lesson().steps
    }

    /// The step being worked on, or `None` once the lesson is finished.
    pub fn current(&self) -> Option<&'static Step> {
        self.steps().get(self.step)
    }

    pub fn finished(&self) -> bool {
        self.step >= self.steps().len()
    }

    /// Move past every step the document already shows done, stopping at
    /// the first that it does not (or that the learner must tick off).
    /// Returns whether the step changed. Steps are only ever passed in order,
    /// so undoing work does not send the learner back: they can see what to
    /// redo, and the lesson does not jump around under them.
    pub fn update(&mut self, doc: &Document) -> bool {
        if self.reviewing {
            return false;
        }
        let before = self.step;
        while let Some(step) = self.current() {
            if step.check.passes(doc) {
                self.step += 1;
            } else {
                break;
            }
        }
        self.step != before
    }

    /// The learner says the current step is done (or skips it).
    pub fn advance(&mut self) {
        self.reviewing = false;
        if !self.finished() {
            self.step += 1;
        }
    }

    /// Back one step, to read it again. The step stays until the learner
    /// moves on, even when the document already shows it done.
    pub fn back(&mut self) {
        self.step = self.step.saturating_sub(1);
        self.reviewing = true;
    }
}

// ---- the lessons ----

static BOUNCING_BALL: Lesson = Lesson {
    title: "Bounce a ball",
    summary: "Keyframes, timing and easing, with one circle.",
    minutes: 5,
    steps: &[
        Step {
            title: "Draw a ball",
            how: "Pick the Ellipse tool in the Tools panel and drag on the canvas. Hold Shift to make a \
                  circle.",
            check: Check::Document(has_ball),
        },
        Step {
            title: "Lift it up on a later frame",
            how: "Click frame 12 in the timeline. Pick Transform Layer and drag the ball up. Fanimate \
                  sets a key on frame 12, and one on the first frame so the ball starts where you drew it.",
            check: Check::Document(ball_moves),
        },
        Step {
            title: "Bring it back down",
            how: "Click frame 24 and drag the ball back down to where it started. Now it goes up and comes \
                  down again.",
            check: Check::Document(ball_bounces),
        },
        Step {
            title: "Make it feel heavy",
            how: "A real ball slows down at the top. In the timeline, drag across the keys to select them, \
                  right-click one of them and pick Ease in and out.",
            check: Check::Document(ball_eases),
        },
        Step {
            title: "Watch it bounce",
            how: "Press Space to play, and Space again to stop. Try moving the middle key closer to the \
                  first to make the ball rise faster.",
            check: Check::Learner,
        },
    ],
};

static ARM_RIG: Lesson = Lesson {
    title: "Rig an arm",
    summary: "Bones, binding and posing, the heart of cut-out animation.",
    minutes: 8,
    steps: &[
        Step {
            title: "Make a bone layer",
            how: "Open the Layer menu and choose New Bone Layer. Bones live in this layer, and artwork \
                  inside it can follow them.",
            check: Check::Document(has_bone_layer),
        },
        Step {
            title: "Add the upper arm",
            how: "Pick the Add Bone tool and drag from the shoulder to the elbow.",
            check: Check::Document(has_a_bone),
        },
        Step {
            title: "Add the forearm",
            how: "With the upper arm still selected, drag again from the elbow to the wrist. The new bone \
                  joins the end of the first, so it moves when the upper arm turns.",
            check: Check::Document(has_joined_bones),
        },
        Step {
            title: "Draw the arm and bind it",
            how: "Choose Layer > New Vector Layer and draw a shape over each bone. In the Layers panel, \
                  drag the new layer onto the bone layer so it sits inside it. Then choose Layer > Bind \
                  Smoothly so the art follows the bones.",
            check: Check::Document(has_bound_art),
        },
        Step {
            title: "Pose it on a later frame",
            how: "Click frame 12, pick Manipulate Bones and drag the forearm to bend the elbow. Fanimate \
                  keys the pose. Press Space to watch the arm move.",
            check: Check::Document(bone_is_posed),
        },
    ],
};

static FLIPBOOK: Lesson = Lesson {
    title: "Draw a flipbook",
    summary: "Frame-by-frame drawing with onion skin, the oldest way to animate.",
    minutes: 6,
    steps: &[
        Step {
            title: "Make a frame-by-frame layer",
            how: "Open the Layer menu and choose New Frame-by-Frame Layer. Each frame you draw on gets a \
                  drawing of its own.",
            check: Check::Document(has_frames_layer),
        },
        Step {
            title: "Turn on onion skin",
            how: "Choose Onion Skin in the View menu. You will see the drawings before and after the one \
                  you are on, faintly, so each new drawing can follow the last.",
            check: Check::Learner,
        },
        Step {
            title: "Draw three drawings",
            how: "Pick the Freehand tool and draw on frame 1. Move to frame 3 and draw the next step, then \
                  frame 5. A blinking eye or a waving flag is enough.",
            check: Check::Document(has_three_drawings),
        },
        Step {
            title: "Flip through it",
            how: "Press Space to play. Each drawing holds until the next one, like the pages of a \
                  flipbook.",
            check: Check::Learner,
        },
    ],
};

// ---- checks ----

/// Every layer in the document, depth first.
fn layers(doc: &Document) -> Vec<&Layer> {
    // `Document::walk` takes a closure over borrowed layers; collecting the
    // references keeps the checks below plain iterator code
    fn go<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
        for l in layers {
            out.push(l);
            if let Some(children) = l.kind.children() {
                go(children, out);
            }
        }
    }
    let mut out = Vec::new();
    go(&doc.layers, &mut out);
    out
}

/// A closed shape: a ball, or anything round enough to stand for one.
fn is_closed(shape: &Shape) -> bool {
    shape
        .path
        .polylines(1.0)
        .iter()
        .any(|(points, closed)| *closed && points.len() >= 3)
}

/// The vector layers that hold a closed shape, with that shape.
fn balls(doc: &Document) -> Vec<(&Layer, &Shape)> {
    layers(doc)
        .into_iter()
        .filter_map(|l| match &l.kind {
            LayerKind::Vector { shapes } => shapes.iter().find(|s| is_closed(s)).map(|s| (l, s)),
            _ => None,
        })
        .collect()
}

fn has_ball(doc: &Document) -> bool {
    !balls(doc).is_empty()
}

/// The middle of a path's points.
fn centre(points: impl Iterator<Item = Vec2>) -> Option<Vec2> {
    let (sum, n) = points.fold((Vec2::ZERO, 0usize), |(s, n), p| (s + p, n + 1));
    (n > 0).then(|| sum / n as f32)
}

/// Where a ball is on each frame it has a key, in document space (y down),
/// from the layer's position keys or, failing those, the shape's point keys.
/// Keys on the rest frame are left out: they hold the pose the drawing
/// started in, not a moment of the animation.
fn ball_path(layer: &Layer, shape: &Shape) -> Vec<(Frame, Vec2, Interpolation)> {
    let position = &layer.transform.position.keys;
    if position.iter().filter(|k| k.frame != REST_FRAME).count() >= 2 {
        return position
            .iter()
            .filter(|k| k.frame != REST_FRAME)
            .map(|k| (k.frame, k.value, k.interp))
            .collect();
    }
    let base = layer.transform.position.base;
    shape
        .path_keys
        .iter()
        .filter(|k| k.frame != REST_FRAME)
        .filter_map(|k| centre(k.value.points()).map(|c| (k.frame, base + c, k.interp)))
        .collect()
}

/// The ball path with the most keys, if any ball has one.
fn best_path(doc: &Document) -> Vec<(Frame, Vec2, Interpolation)> {
    balls(doc)
        .into_iter()
        .map(|(l, s)| ball_path(l, s))
        .max_by_key(|p| p.len())
        .unwrap_or_default()
}

/// Smallest movement that counts, in document units, so a nudge by accident
/// is not taken for a bounce.
const MOVED: f32 = 4.0;

fn ball_moves(doc: &Document) -> bool {
    let path = best_path(doc);
    path.windows(2).any(|w| w[0].1.distance(w[1].1) >= MOVED)
}

/// Down, up, down: some key is higher on the page (smaller y) than a key
/// before it and a key after it.
fn ball_bounces(doc: &Document) -> bool {
    let path = best_path(doc);
    (1..path.len()).any(|i| {
        let y = path[i].1.y;
        path[..i].iter().any(|k| k.1.y - y >= MOVED) && path[i + 1..].iter().any(|k| k.1.y - y >= MOVED)
    })
}

/// A bouncing ball with an easing or a drawn curve on one of its keys.
fn ball_eases(doc: &Document) -> bool {
    ball_bounces(doc)
        && best_path(doc)
            .iter()
            .any(|k| matches!(k.2, Interpolation::Ease(_) | Interpolation::Bezier(_)))
}

fn skeletons(doc: &Document) -> Vec<&fanimate_core::Skeleton> {
    layers(doc)
        .into_iter()
        .filter_map(|l| match &l.kind {
            LayerKind::Bone { skeleton, .. } => Some(skeleton),
            _ => None,
        })
        .collect()
}

fn has_bone_layer(doc: &Document) -> bool {
    !skeletons(doc).is_empty()
}

fn has_a_bone(doc: &Document) -> bool {
    skeletons(doc).iter().any(|s| !s.bones.is_empty())
}

fn has_joined_bones(doc: &Document) -> bool {
    skeletons(doc)
        .iter()
        .any(|s| s.bones.iter().any(|b| b.parent.is_some()))
}

/// A shape inside a bone layer that follows a bone, rigidly or smoothly.
fn has_bound_art(doc: &Document) -> bool {
    fn bound_in(layers: &[Layer]) -> bool {
        layers.iter().any(|l| match &l.kind {
            LayerKind::Vector { shapes } => shapes.iter().any(|s| s.bone.is_some() || s.skin.is_some()),
            k => k.children().is_some_and(|c| bound_in(c)),
        })
    }
    layers(doc).into_iter().any(|l| match &l.kind {
        LayerKind::Bone { children, .. } => bound_in(children),
        _ => false,
    })
}

/// A bone angle keyed on a frame after the document's first, so the arm
/// moves rather than only sitting in a new rest pose.
fn bone_is_posed(doc: &Document) -> bool {
    skeletons(doc).iter().any(|s| {
        s.bones
            .iter()
            .any(|b| b.angle.keys.iter().any(|k| k.frame > doc.start))
    })
}

fn frames_layers(doc: &Document) -> Vec<&Vec<fanimate_core::Cel>> {
    layers(doc)
        .into_iter()
        .filter_map(|l| match &l.kind {
            LayerKind::Frames { cels } => Some(cels),
            _ => None,
        })
        .collect()
}

fn has_frames_layer(doc: &Document) -> bool {
    !frames_layers(doc).is_empty()
}

fn has_three_drawings(doc: &Document) -> bool {
    frames_layers(doc).iter().any(|cels| {
        cels.iter()
            .filter(|c| {
                !(c.rough.is_empty() && c.colour.is_empty() && c.line.is_empty() && c.overlay.is_empty())
            })
            .count()
            >= 3
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fanimate_core::{Cel, Color, Easing, Path, Skeleton, Style};

    fn doc() -> Document {
        let mut d = Document::new("lesson", 800.0, 600.0, 24.0);
        d.start = 1;
        d.end = 48;
        d
    }

    fn style() -> Style {
        Style::fill(Color::BLACK)
    }

    fn add(d: &mut Document, name: &str, kind: LayerKind) -> usize {
        let layer = d.new_layer(name, kind);
        d.layers.push(layer);
        d.layers.len() - 1
    }

    fn ball_doc() -> Document {
        let mut d = doc();
        add(
            &mut d,
            "ball",
            LayerKind::vector(vec![Shape::new(
                "ball",
                Path::circle(Vec2::new(400.0, 500.0), 40.0),
                style(),
            )]),
        );
        d
    }

    fn key_ball(d: &mut Document, frame: Frame, y: f32, interp: Interpolation) {
        let position = &mut d.layers[0].transform.position;
        position.set_key(frame, Vec2::new(0.0, y), interp);
    }

    #[test]
    fn every_lesson_has_steps_with_words_and_no_em_dash() {
        for id in LessonId::ALL {
            let lesson = id.lesson();
            assert!(!lesson.title.is_empty() && !lesson.summary.is_empty() && lesson.minutes > 0);
            assert!(!lesson.steps.is_empty(), "{}", lesson.title);
            for step in lesson.steps {
                assert!(!step.title.is_empty() && !step.how.is_empty(), "{}", lesson.title);
                assert!(!step.how.contains('\u{2014}'), "{}", step.title);
            }
            // a lesson that only the learner can tick off teaches nothing
            // the app can confirm
            assert!(
                lesson.steps.iter().any(|s| matches!(s.check, Check::Document(_))),
                "{}",
                lesson.title
            );
        }
        assert_eq!(LessonId::BouncingBall.next(), Some(LessonId::ArmRig));
        assert_eq!(LessonId::Flipbook.next(), None);
    }

    #[test]
    fn an_empty_document_passes_no_check() {
        let d = doc();
        for id in LessonId::ALL {
            for step in id.lesson().steps {
                assert!(!step.check.passes(&d), "{}", step.title);
            }
        }
        // the untitled document's empty layer is not a ball either
        assert!(!has_ball(&crate::Editor::untitled().doc));
    }

    #[test]
    fn the_ball_lesson_follows_the_drawing_up_and_down_and_then_the_easing() {
        let mut d = doc();
        let mut p = Progress::start(LessonId::BouncingBall);
        assert!(!p.update(&d));
        assert_eq!(p.step, 0);

        d = ball_doc();
        assert!(p.update(&d));
        assert_eq!(p.step, 1, "drawn");

        // a key on the rest frame and one on frame 1 at the same place is
        // not movement
        key_ball(&mut d, REST_FRAME, 0.0, Interpolation::Smooth);
        key_ball(&mut d, 1, 0.0, Interpolation::Smooth);
        assert!(!p.update(&d));

        key_ball(&mut d, 12, -200.0, Interpolation::Smooth);
        assert!(p.update(&d));
        assert_eq!(p.step, 2, "lifted");

        key_ball(&mut d, 24, 0.0, Interpolation::Smooth);
        assert!(p.update(&d));
        assert_eq!(p.step, 3, "down again");

        key_ball(&mut d, 12, -200.0, Interpolation::Ease(Easing::EaseInOut));
        assert!(p.update(&d));
        assert_eq!(p.step, 4, "eased");

        // the last step is the learner's
        assert!(!p.update(&d));
        p.advance();
        assert!(p.finished());
        assert!(p.current().is_none());
        p.advance();
        assert_eq!(p.step, p.steps().len(), "advancing past the end stays at the end");
    }

    #[test]
    fn a_ball_going_up_only_or_wobbling_is_not_a_bounce() {
        let mut d = ball_doc();
        key_ball(&mut d, 1, 0.0, Interpolation::Smooth);
        key_ball(&mut d, 12, -200.0, Interpolation::Smooth);
        key_ball(&mut d, 24, -300.0, Interpolation::Smooth);
        assert!(ball_moves(&d));
        assert!(!ball_bounces(&d), "always rising");

        let mut d = ball_doc();
        key_ball(&mut d, 1, 0.0, Interpolation::Smooth);
        key_ball(&mut d, 12, -1.0, Interpolation::Smooth);
        key_ball(&mut d, 24, 0.0, Interpolation::Smooth);
        assert!(!ball_moves(&d), "a nudge is not a move");
        assert!(!ball_bounces(&d));
    }

    #[test]
    fn a_ball_moved_by_its_points_counts_too() {
        let mut d = ball_doc();
        let LayerKind::Vector { shapes } = &mut d.layers[0].kind else {
            unreachable!()
        };
        let shape = &mut shapes[0];
        for (frame, y) in [(1, 500.0), (12, 300.0), (24, 500.0)] {
            let path = Path::circle(Vec2::new(400.0, y), 40.0);
            fanimate_core::anim::set_key_in(&mut shape.path_keys, frame, path, Interpolation::Smooth);
        }
        assert!(ball_bounces(&d));
        assert!(!ball_eases(&d));
    }

    #[test]
    fn the_arm_lesson_needs_joined_bones_bound_art_and_a_later_pose() {
        let mut d = doc();
        let mut p = Progress::start(LessonId::ArmRig);
        let rig = add(
            &mut d,
            "arm",
            LayerKind::Bone {
                skeleton: Skeleton::default(),
                children: Vec::new(),
            },
        );
        assert!(p.update(&d));
        assert_eq!(p.step, 1, "bone layer");

        let LayerKind::Bone { skeleton, .. } = &mut d.layers[rig].kind else {
            unreachable!()
        };
        let upper = skeleton.add("upper", None, Vec2::ZERO, 80.0, 0.0);
        assert!(p.update(&d));
        assert_eq!(p.step, 2, "one bone");

        let LayerKind::Bone { skeleton, .. } = &mut d.layers[rig].kind else {
            unreachable!()
        };
        skeleton.add("fore", Some(upper), Vec2::new(80.0, 0.0), 70.0, 0.0);
        assert!(p.update(&d));
        assert_eq!(p.step, 3, "joined");

        // art in the bone layer that follows no bone does not count
        let unbound = Shape::new(
            "arm",
            Path::rect(Vec2::ZERO, Vec2::new(150.0, 20.0), 0.0),
            style(),
        );
        let art = d.new_layer("art", LayerKind::vector(vec![unbound.clone()]));
        let LayerKind::Bone { children, .. } = &mut d.layers[rig].kind else {
            unreachable!()
        };
        children.push(art);
        assert!(!p.update(&d));
        let LayerKind::Bone { children, .. } = &mut d.layers[rig].kind else {
            unreachable!()
        };
        let LayerKind::Vector { shapes } = &mut children[0].kind else {
            unreachable!()
        };
        shapes[0] = unbound.bound_to(1);
        assert!(p.update(&d));
        assert_eq!(p.step, 4, "bound");

        // a key on the first frame only sets a pose; a later one animates
        let LayerKind::Bone { skeleton, .. } = &mut d.layers[rig].kind else {
            unreachable!()
        };
        skeleton.bones[1].angle.set_key(1, 0.5, Interpolation::Smooth);
        assert!(!p.update(&d));
        let LayerKind::Bone { skeleton, .. } = &mut d.layers[rig].kind else {
            unreachable!()
        };
        skeleton.bones[1].angle.set_key(12, 1.0, Interpolation::Smooth);
        assert!(p.update(&d));
        assert!(p.finished());
    }

    #[test]
    fn bound_art_must_be_inside_a_bone_layer() {
        let mut d = doc();
        let shape = Shape::new("arm", Path::circle(Vec2::ZERO, 10.0), style()).bound_to(0);
        add(&mut d, "loose", LayerKind::vector(vec![shape]));
        assert!(!has_bound_art(&d));
    }

    #[test]
    fn the_flipbook_lesson_counts_drawings_not_empty_frames() {
        let mut d = doc();
        let mut p = Progress::start(LessonId::Flipbook);
        let frames = add(&mut d, "flip", LayerKind::Frames { cels: Vec::new() });
        assert!(p.update(&d));
        assert_eq!(p.step, 1, "layer");
        // onion skin is the learner's to tick
        assert!(!p.update(&d));
        p.advance();

        let line = Shape::new("line", Path::line(Vec2::ZERO, Vec2::new(10.0, 10.0)), style());
        let LayerKind::Frames { cels } = &mut d.layers[frames].kind else {
            unreachable!()
        };
        for frame in [1, 3] {
            let mut cel = Cel::new(frame);
            cel.line.push(line.clone());
            cels.push(cel);
        }
        cels.push(Cel::new(4));
        assert!(!p.update(&d), "an empty drawing does not count");
        let LayerKind::Frames { cels } = &mut d.layers[frames].kind else {
            unreachable!()
        };
        let mut cel = Cel::new(5);
        cel.rough.push(line);
        cels.push(cel);
        assert!(p.update(&d));
        assert_eq!(p.step, 3);
    }

    #[test]
    fn progress_never_goes_back_by_itself_and_back_stops_at_the_start() {
        let mut d = ball_doc();
        let mut p = Progress::start(LessonId::BouncingBall);
        p.update(&d);
        assert_eq!(p.step, 1);
        d.layers.clear();
        assert!(!p.update(&d));
        assert_eq!(p.step, 1, "removing the ball does not undo the step");
        p.back();
        p.back();
        assert_eq!(p.step, 0);
        // a step read again stays put until the learner moves on
        let d = ball_doc();
        assert!(!p.update(&d));
        assert_eq!(p.step, 0);
        p.advance();
        assert_eq!(p.step, 1);
        assert!(!p.update(&d), "the next step is not done yet");
    }
}
