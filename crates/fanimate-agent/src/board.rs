//! How several chats working on one project keep out of each other's way.
//!
//! A chat that changes a layer holds it until its task ends, and another chat
//! that tries to change it is refused and told who has it. Nobody locks the
//! person out: when they change a held layer, the chat holding it is refused
//! once and told to read it again. Each chat may leave a short note that the
//! others, and the person, can read.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use fanimate_core::{Document, Layer};

/// The longest note a chat may leave, in characters.
pub const MOST_NOTE: usize = 300;

/// Something a chat can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Camera,
    Layer(u32),
}

/// What each thing in a document looks like, so two moments can be compared.
pub type Prints = BTreeMap<Target, u64>;

/// A fingerprint of every layer and of the camera. A layer's own content and
/// the layer it sits in count. Its place among its siblings and what is inside
/// it do not, so adding a layer to a group leaves the group as it was.
pub fn prints(doc: &Document) -> Prints {
    fn print(value: &impl serde::Serialize, parent: u32) -> u64 {
        let mut hasher = DefaultHasher::new();
        parent.hash(&mut hasher);
        serde_json::to_string(value).unwrap_or_default().hash(&mut hasher);
        hasher.finish()
    }
    fn walk(layers: &[Layer], parent: u32, out: &mut Prints) {
        for layer in layers {
            let mut own = layer.clone();
            if let Some(children) = own.kind.children_mut() {
                children.clear();
            }
            out.insert(Target::Layer(layer.id.0), print(&own, parent));
            if let Some(children) = layer.kind.children() {
                walk(children, layer.id.0, out);
            }
        }
    }
    let mut out = Prints::new();
    out.insert(Target::Camera, print(&doc.camera, 0));
    walk(&doc.layers, 0, &mut out);
    out
}

/// What is different between two moments: changed, removed or new.
pub fn changed(before: &Prints, after: &Prints) -> BTreeSet<Target> {
    let edited = before
        .iter()
        .filter(|(t, print)| after.get(t) != Some(print))
        .map(|(t, _)| *t);
    let new = after.keys().filter(|t| !before.contains_key(t)).copied();
    edited.chain(new).collect()
}

/// One chat on the board.
#[derive(Clone, Debug, Default)]
pub struct Seat {
    /// The project it works on.
    pub project: u64,
    /// What the person calls it.
    pub title: String,
    /// What it last said about its work.
    pub note: String,
    /// What it holds, and how each looked when it last left it.
    holds: BTreeMap<Target, u64>,
    /// The mark of the last undo step it made.
    pub last_step: Option<u64>,
}

impl Seat {
    pub fn holds(&self) -> impl Iterator<Item = Target> + '_ {
        self.holds.keys().copied()
    }
}

/// Why a change was not allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another chat has it.
    Held { target: Target, by: String },
    /// The person changed it since the chat last did.
    Changed(Target),
}

/// Every chat that has touched or said something about a project, by the
/// chat's number.
#[derive(Debug, Default)]
pub struct Board {
    seats: BTreeMap<u32, Seat>,
}

impl Board {
    fn seat(&mut self, chat: u32, project: u64, title: &str) -> &mut Seat {
        let seat = self.seats.entry(chat).or_default();
        if seat.project != project {
            *seat = Seat::default();
        }
        seat.project = project;
        title.clone_into(&mut seat.title);
        seat
    }

    /// Whether `chat` may make a change that took the project from `before`
    /// to `after`. When it may, what it changed is now its to hold. When it
    /// may not, the caller puts the project back.
    pub fn change(
        &mut self,
        chat: u32,
        project: u64,
        title: &str,
        before: &Prints,
        after: &Prints,
    ) -> Result<(), Refused> {
        let changed = changed(before, after);
        for target in &changed {
            if let Some((_, other)) = self.holder(project, *target, chat) {
                return Err(Refused::Held {
                    target: *target,
                    by: other.title.clone(),
                });
            }
        }
        let seat = self.seat(chat, project, title);
        for target in &changed {
            let stale = seat
                .holds
                .get(target)
                .is_some_and(|left| before.get(target) != Some(left));
            if stale {
                // told once: from now on it has seen how it is
                match before.get(target) {
                    Some(now) => seat.holds.insert(*target, *now),
                    None => seat.holds.remove(target),
                };
                return Err(Refused::Changed(*target));
            }
        }
        for target in changed {
            match after.get(&target) {
                Some(print) => seat.holds.insert(target, *print),
                None => seat.holds.remove(&target),
            };
        }
        Ok(())
    }

    /// The chat other than `chat` that holds `target`.
    pub fn holder(&self, project: u64, target: Target, chat: u32) -> Option<(u32, &Seat)> {
        self.seats
            .iter()
            .find(|(id, s)| **id != chat && s.project == project && s.holds.contains_key(&target))
            .map(|(id, s)| (*id, s))
    }

    /// Whether a chat other than `chat` holds anything in `project`.
    pub fn others_hold(&self, project: u64, chat: u32) -> bool {
        self.seats
            .iter()
            .any(|(id, s)| *id != chat && s.project == project && !s.holds.is_empty())
    }

    pub fn note(&mut self, chat: u32, project: u64, title: &str, note: &str) {
        let note: String = note.trim().chars().take(MOST_NOTE).collect();
        self.seat(chat, project, title).note = note;
    }

    pub fn last_step(&self, chat: u32) -> Option<u64> {
        self.seats.get(&chat)?.last_step
    }

    pub fn stepped(&mut self, chat: u32, mark: u64) {
        if let Some(seat) = self.seats.get_mut(&chat) {
            seat.last_step = Some(mark);
        }
    }

    pub fn of(&self, chat: u32) -> Option<&Seat> {
        self.seats.get(&chat)
    }

    /// The chats on `project`, oldest first.
    pub fn on(&self, project: u64) -> impl Iterator<Item = (u32, &Seat)> {
        self.seats
            .iter()
            .filter(move |(_, s)| s.project == project)
            .map(|(id, s)| (*id, s))
    }

    /// Its task ended: what it held is free. Its note stays.
    pub fn release(&mut self, chat: u32) {
        if let Some(seat) = self.seats.get_mut(&chat) {
            seat.holds.clear();
        }
    }

    /// Drop the chats that are gone.
    pub fn retain(&mut self, open: impl Fn(u32) -> bool) {
        self.seats.retain(|id, _| open(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pairs: &[(u32, u64)]) -> Prints {
        pairs.iter().map(|(id, p)| (Target::Layer(*id), *p)).collect()
    }

    #[test]
    fn a_layer_is_held_until_its_chat_is_done() {
        let mut board = Board::default();
        assert_eq!(board.change(1, 7, "Walk", &at(&[(5, 1)]), &at(&[(5, 2)])), Ok(()));
        let refused = board.change(2, 7, "Mouth", &at(&[(5, 2)]), &at(&[(5, 3)]));
        assert_eq!(
            refused,
            Err(Refused::Held {
                target: Target::Layer(5),
                by: "Walk".into()
            })
        );
        // another layer, and another project, are free
        assert_eq!(
            board.change(2, 7, "Mouth", &at(&[(5, 2)]), &at(&[(5, 2), (6, 1)])),
            Ok(())
        );
        assert_eq!(
            board.change(3, 8, "Other", &at(&[(5, 1)]), &at(&[(5, 9)])),
            Ok(())
        );
        board.release(1);
        assert_eq!(
            board.change(2, 7, "Mouth", &at(&[(5, 2)]), &at(&[(5, 3)])),
            Ok(())
        );
    }

    #[test]
    fn the_person_changing_a_held_layer_is_told_once() {
        let mut board = Board::default();
        board
            .change(1, 7, "Walk", &at(&[(5, 1)]), &at(&[(5, 2)]))
            .unwrap();
        // the person made it 9
        let next = (at(&[(5, 9)]), at(&[(5, 10)]));
        assert_eq!(
            board.change(1, 7, "Walk", &next.0, &next.1),
            Err(Refused::Changed(Target::Layer(5)))
        );
        assert_eq!(board.change(1, 7, "Walk", &next.0, &next.1), Ok(()));
    }

    #[test]
    fn a_change_elsewhere_is_not_a_change_to_a_group_or_the_camera() {
        let mut doc = Document::new("t", 100.0, 100.0, 24.0);
        let before = prints(&doc);
        doc.name = "renamed".into();
        assert!(changed(&before, &prints(&doc)).is_empty());
    }
}
