//! What the user is editing: pieces of one or more videos, in order.
//!
//! Nothing here touches the files. A cut only changes where pieces start and end,
//! and a removed piece stays in the list, marked as not kept.

use std::{path::PathBuf, sync::Arc};

/// Time in microseconds.
pub type Us = i64;
pub const SECOND: Us = 1_000_000;

/// Shorter pieces are not created. It is about one image at 60 FPS.
pub const MIN_PIECE: Us = 16_000;
const MAX_UNDO: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub path: PathBuf,
    pub duration: Us,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// As FFmpeg calls it.
    pub codec: String,
    pub has_audio: bool,
    /// Bits per second of the whole file.
    pub bit_rate: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub media: Arc<Media>,
    pub start: Us,
    pub end: Us,
    pub kept: bool,
    /// Which addition to the timeline it comes from. The same video can be joined twice.
    pub block: u32,
}

impl Piece {
    pub fn len(&self) -> Us {
        self.end - self.start
    }

    /// Whether `next` continues exactly where this piece ends.
    fn continues_into(&self, next: &Piece) -> bool {
        self.block == next.block && self.end == next.start
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub piece: usize,
    /// Time inside the video, not inside the timeline.
    pub time: Us,
}

pub struct Edit {
    pieces: Vec<Piece>,
    undo: Vec<Vec<Piece>>,
    redo: Vec<Vec<Piece>>,
    pub selected: usize,
    /// Position in the timeline, removed pieces included.
    pub position: Us,
}

impl Edit {
    pub fn new(media: Arc<Media>) -> Self {
        Self {
            pieces: vec![whole(media, 0)],
            undo: Vec::new(),
            redo: Vec::new(),
            selected: 0,
            position: 0,
        }
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    pub fn kept(&self) -> impl Iterator<Item = &Piece> {
        self.pieces.iter().filter(|piece| piece.kept)
    }

    pub fn total(&self) -> Us {
        self.pieces.iter().map(Piece::len).sum()
    }

    pub fn kept_total(&self) -> Us {
        self.kept().map(Piece::len).sum()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Where a piece begins in the timeline.
    pub fn offset(&self, piece: usize) -> Us {
        self.pieces[..piece].iter().map(Piece::len).sum()
    }

    pub fn place(&self, position: Us) -> Place {
        let mut left = position.max(0);
        for (index, piece) in self.pieces.iter().enumerate() {
            if left < piece.len() {
                return Place {
                    piece: index,
                    time: piece.start + left,
                };
            }
            left -= piece.len();
        }
        let last = self.pieces.len() - 1;
        Place {
            piece: last,
            time: self.pieces[last].end - 1,
        }
    }

    pub fn position_of(&self, place: Place) -> Us {
        let piece = place.piece.min(self.pieces.len() - 1);
        let inside = (place.time - self.pieces[piece].start).clamp(0, self.pieces[piece].len());
        self.offset(piece) + inside
    }

    /// How much of the final video there is before a timeline position.
    pub fn kept_before(&self, position: Us) -> Us {
        let mut offset = 0;
        let mut kept = 0;
        for piece in &self.pieces {
            if piece.kept {
                kept += (position - offset).clamp(0, piece.len());
            }
            offset += piece.len();
        }
        kept
    }

    /// Cuts the piece under the position in two. Both stay in the video.
    pub fn split(&mut self) -> bool {
        let place = self.place(self.position);
        let piece = &self.pieces[place.piece];
        if place.time - piece.start < MIN_PIECE || piece.end - place.time < MIN_PIECE {
            return false;
        }
        self.remember();
        self.cut(place);
        self.selected = place.piece + 1;
        true
    }

    /// Leaves out everything in this piece before (or after) the position. On a
    /// removed piece it does the opposite: brings back up to the position.
    pub fn trim(&mut self, side: Side) -> bool {
        let place = self.place(self.position);
        let index = place.piece;
        let piece = &self.pieces[index];
        let (before, after) = (place.time - piece.start, piece.end - place.time);
        let removed = if side == Side::Start { before } else { after };
        let remaining = piece.len() - removed;
        let grows = !piece.kept;
        if piece.kept && (removed < MIN_PIECE || remaining < MIN_PIECE) {
            return false;
        }
        if !piece.kept && remaining < MIN_PIECE {
            return false;
        }
        self.remember();
        if removed < MIN_PIECE {
            self.pieces[index].kept = true;
            self.selected = index;
        } else {
            self.cut(place);
            let (kept, out) = match side {
                Side::Start => (index + 1, index),
                Side::End => (index, index + 1),
            };
            self.pieces[kept].kept = true;
            self.pieces[out].kept = false;
            self.selected = kept;
        }
        // Growing a kept piece makes it one with the neighbor on the far side.
        let selected = self.selected;
        if grows && side == Side::Start && self.joins_kept(selected) {
            self.merge(selected);
        } else if grows && side == Side::End && selected > 0 && self.joins_kept(selected - 1) {
            self.merge(selected - 1);
            self.selected = selected - 1;
        }
        self.tidy();
        // Exactly on the cut would already be the next piece.
        self.position = self.offset(self.selected);
        if side == Side::End {
            self.position += self.pieces[self.selected].len() - 1;
        }
        true
    }

    /// Removes a piece, or brings it back if it was removed.
    pub fn toggle(&mut self, index: usize) -> bool {
        if index >= self.pieces.len() {
            return false;
        }
        self.remember();
        self.selected = index;
        self.pieces[index].kept = !self.pieces[index].kept;
        // A joined video with nothing left goes away. The first one stays.
        let block = self.pieces[index].block;
        if block != 0 && !self.pieces.iter().any(|p| p.block == block && p.kept) {
            let place = self.place(self.position);
            self.pieces.retain(|piece| piece.block != block);
            self.selected = index.min(self.pieces.len() - 1);
            self.position = if place.piece < self.pieces.len() {
                self.position_of(place)
            } else {
                self.total()
            };
        }
        self.tidy();
        true
    }

    pub fn move_piece(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.pieces.len() || to >= self.pieces.len() {
            return false;
        }
        self.remember();
        let piece = self.pieces.remove(from);
        self.pieces.insert(to, piece);
        self.selected = to;
        self.position = self.offset(to);
        true
    }

    /// Adds another video at the end.
    pub fn join(&mut self, media: Arc<Media>) {
        self.remember();
        // Undo can bring back blocks, so their numbers are not reused either.
        let block = std::iter::once(&self.pieces)
            .chain(&self.undo)
            .flatten()
            .map(|piece| piece.block)
            .max()
            .unwrap_or(0)
            + 1;
        self.pieces.push(whole(media, block));
        self.selected = self.pieces.len() - 1;
    }

    /// Call it once before the `drag_edge` calls of one gesture.
    pub fn begin_drag(&mut self) {
        self.remember();
    }

    /// Moves one edge of a kept piece to a time of its video. The neighbor that
    /// holds the removed part gives or takes the difference.
    pub fn drag_edge(&mut self, index: usize, side: Side, time: Us) -> usize {
        let mut index = index;
        if index >= self.pieces.len() || !self.pieces[index].kept {
            return index;
        }
        match side {
            Side::Start => {
                let has_room = index > 0
                    && !self.pieces[index - 1].kept
                    && self.pieces[index - 1].continues_into(&self.pieces[index]);
                let least = if has_room {
                    self.pieces[index - 1].start
                } else {
                    self.pieces[index].start
                };
                let time = snap(time, least).clamp(least, self.pieces[index].end - MIN_PIECE);
                if has_room {
                    self.pieces[index - 1].end = time;
                } else if time > self.pieces[index].start {
                    let mut out = self.pieces[index].clone();
                    out.end = time;
                    out.kept = false;
                    self.pieces.insert(index, out);
                    index += 1;
                }
                self.pieces[index].start = time;
                if index > 0 && self.pieces[index - 1].len() <= 0 {
                    self.pieces.remove(index - 1);
                    index -= 1;
                }
                self.position = self.offset(index);
            }
            Side::End => {
                let has_room = index + 1 < self.pieces.len()
                    && !self.pieces[index + 1].kept
                    && self.pieces[index].continues_into(&self.pieces[index + 1]);
                let most = if has_room {
                    self.pieces[index + 1].end
                } else {
                    self.pieces[index].end
                };
                let time = snap(time, most).clamp(self.pieces[index].start + MIN_PIECE, most);
                if has_room {
                    self.pieces[index + 1].start = time;
                } else if time < self.pieces[index].end {
                    let mut out = self.pieces[index].clone();
                    out.start = time;
                    out.kept = false;
                    self.pieces.insert(index + 1, out);
                }
                self.pieces[index].end = time;
                if index + 1 < self.pieces.len() && self.pieces[index + 1].len() <= 0 {
                    self.pieces.remove(index + 1);
                }
                self.position = self.offset(index) + self.pieces[index].len() - 1;
            }
        }
        self.selected = index;
        index
    }

    /// Forgets the gesture if nothing changed.
    pub fn end_drag(&mut self) {
        if self.undo.last() == Some(&self.pieces) {
            self.undo.pop();
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.pieces, previous));
        self.stay_inside();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.pieces, next));
        self.stay_inside();
        true
    }

    fn stay_inside(&mut self) {
        self.position = self.position.clamp(0, self.total());
        self.selected = self.place(self.position).piece;
    }

    fn remember(&mut self) {
        self.redo.clear();
        self.undo.push(self.pieces.clone());
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }

    fn cut(&mut self, place: Place) {
        let mut second = self.pieces[place.piece].clone();
        second.start = place.time;
        self.pieces[place.piece].end = place.time;
        self.pieces.insert(place.piece + 1, second);
    }

    fn joins_kept(&self, index: usize) -> bool {
        index + 1 < self.pieces.len()
            && self.pieces[index].kept
            && self.pieces[index + 1].kept
            && self.pieces[index].continues_into(&self.pieces[index + 1])
    }

    fn merge(&mut self, index: usize) {
        self.pieces[index].end = self.pieces[index + 1].end;
        self.pieces.remove(index + 1);
    }

    /// Joins removed neighbors. Kept ones stay apart: the user split them.
    fn tidy(&mut self) {
        let mut index = 0;
        while index + 1 < self.pieces.len() {
            let (piece, next) = (&self.pieces[index], &self.pieces[index + 1]);
            if !piece.kept && !next.kept && piece.continues_into(next) {
                self.merge(index);
                if self.selected > index {
                    self.selected -= 1;
                }
            } else {
                index += 1;
            }
        }
    }
}

/// Dragging almost to the limit means the limit.
fn snap(time: Us, limit: Us) -> Us {
    if (time - limit).abs() < MIN_PIECE {
        limit
    } else {
        time
    }
}

fn whole(media: Arc<Media>, block: u32) -> Piece {
    Piece {
        start: 0,
        end: media.duration,
        kept: true,
        block,
        media,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn media(name: &str, seconds: i64) -> Arc<Media> {
        Arc::new(Media {
            path: name.into(),
            duration: seconds * SECOND,
            width: 1920,
            height: 1080,
            fps: 60.0,
            codec: "h264".into(),
            has_audio: true,
            bit_rate: 40_000_000,
        })
    }

    fn kept(edit: &Edit) -> Vec<(i64, i64)> {
        edit.kept()
            .map(|p| (p.start / SECOND, p.end / SECOND))
            .collect()
    }

    fn at(edit: &mut Edit, seconds: i64) -> &mut Edit {
        edit.position = seconds * SECOND;
        edit
    }

    #[test]
    fn start_and_end_leave_the_middle() {
        let mut edit = Edit::new(media("a", 60));
        assert!(at(&mut edit, 10).trim(Side::Start));
        assert!(at(&mut edit, 25).trim(Side::End));
        assert_eq!(kept(&edit), [(10, 25)]);
        assert_eq!(edit.place(edit.position).piece, edit.selected);
        // The start can move back into what was removed, and so can the end.
        assert!(at(&mut edit, 5).trim(Side::Start));
        assert!(at(&mut edit, 40).trim(Side::End));
        assert_eq!(kept(&edit), [(5, 40)]);
        assert_eq!(edit.pieces().len(), 3);
        assert_eq!(edit.total(), 60 * SECOND);
    }

    #[test]
    fn split_keeps_both_parts_and_the_middle_can_go() {
        let mut edit = Edit::new(media("a", 60));
        assert!(at(&mut edit, 20).split());
        assert!(at(&mut edit, 45).split());
        assert_eq!(kept(&edit), [(0, 20), (20, 45), (45, 60)]);
        edit.toggle(1);
        assert_eq!(kept(&edit), [(0, 20), (45, 60)]);
        assert_eq!(edit.kept_total(), 35 * SECOND);
        assert_eq!(edit.kept_before(50 * SECOND), 25 * SECOND);
        edit.toggle(1);
        assert_eq!(kept(&edit), [(0, 20), (20, 45), (45, 60)]);
    }

    #[test]
    fn cuts_at_the_very_edge_do_nothing() {
        let mut edit = Edit::new(media("a", 60));
        assert!(!edit.split());
        assert!(!edit.trim(Side::Start));
        edit.position = edit.total();
        assert!(!edit.split());
        assert!(!edit.trim(Side::End));
        assert!(!edit.can_undo());
    }

    #[test]
    fn joined_videos_can_be_cut_moved_and_removed() {
        let mut edit = Edit::new(media("a", 30));
        edit.join(media("b", 20));
        edit.join(media("a", 30));
        at(&mut edit, 40).trim(Side::End);
        assert_eq!(kept(&edit), [(0, 30), (0, 10), (0, 30)]);
        assert!(edit.move_piece(1, 0));
        assert_eq!(edit.pieces()[0].media.path.to_str(), Some("b"));
        // Removing all of a joined video takes it off the timeline.
        assert!(edit.toggle(0));
        assert_eq!(kept(&edit), [(0, 30), (0, 30)]);
        assert_eq!(edit.pieces().len(), 2);
        edit.undo();
        assert_eq!(edit.pieces().len(), 4);
    }

    #[test]
    fn the_same_video_twice_is_not_merged() {
        let mut edit = Edit::new(media("a", 30));
        edit.join(media("a", 30));
        at(&mut edit, 20).trim(Side::End);
        at(&mut edit, 40).trim(Side::Start);
        assert_eq!(kept(&edit), [(0, 20), (10, 30)]);
        assert_eq!(edit.pieces().len(), 4);
    }

    #[test]
    fn dragging_an_edge_takes_and_gives_back() {
        let mut edit = Edit::new(media("a", 60));
        edit.begin_drag();
        let index = edit.drag_edge(0, Side::Start, 10 * SECOND);
        assert_eq!(index, 1);
        let index = edit.drag_edge(index, Side::Start, 15 * SECOND);
        edit.drag_edge(index, Side::End, 40 * SECOND);
        assert_eq!(kept(&edit), [(15, 40)]);
        let index = edit.drag_edge(index, Side::Start, -5 * SECOND);
        assert_eq!(index, 0);
        edit.drag_edge(index, Side::End, 99 * SECOND);
        assert_eq!(kept(&edit), [(0, 60)]);
        assert_eq!(edit.pieces().len(), 1);
        edit.end_drag();
        assert!(!edit.can_undo());
    }

    #[test]
    fn undo_and_redo_walk_every_change() {
        let mut edit = Edit::new(media("a", 60));
        let mut states = vec![edit.pieces().to_vec()];
        at(&mut edit, 10).trim(Side::Start);
        states.push(edit.pieces().to_vec());
        at(&mut edit, 30).split();
        states.push(edit.pieces().to_vec());
        edit.move_piece(1, 2);
        states.push(edit.pieces().to_vec());
        edit.join(media("b", 5));
        for state in states.iter().rev() {
            assert!(edit.undo());
            assert_eq!(edit.pieces(), state);
        }
        assert!(!edit.undo());
        for state in &states[1..] {
            assert!(edit.redo());
            assert_eq!(edit.pieces(), state);
        }
        // A new change forgets what was undone.
        at(&mut edit, 5).split();
        assert!(!edit.can_redo());
    }

    #[test]
    fn places_and_positions_match() {
        let mut edit = Edit::new(media("a", 30));
        edit.join(media("b", 20));
        edit.move_piece(1, 0);
        for seconds in [0, 5, 19, 20, 35, 49] {
            let position = seconds * SECOND;
            assert_eq!(edit.position_of(edit.place(position)), position);
        }
        assert_eq!(edit.place(99 * SECOND).piece, 1);
    }
}
