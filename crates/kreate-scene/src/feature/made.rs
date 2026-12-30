//! What the features of a body have made on the way, for those that repeat it:
//! a pattern, a ring, a mirror.

use super::{Feature, Operation};

/// A solid of its own a feature made, `P`, and what was done with it.
pub type Piece<P> = (P, Operation);

/// Every feature's pieces so far, in the body's space.
#[derive(Clone, Debug)]
pub struct Made<P> {
    /// The last one made from a sketch: what a pattern repeats that names no
    /// feature.
    last: Option<Piece<P>>,
    /// Each one's by its order; a pattern's are its copies.
    each: Vec<(u64, Vec<Piece<P>>)>,
}

impl<P> Default for Made<P> {
    fn default() -> Self {
        Self {
            last: None,
            each: Vec::new(),
        }
    }
}

impl<P: Clone> Made<P> {
    /// `f` made this of its own.
    pub fn put(&mut self, f: &Feature, piece: P) {
        self.last = Some((piece.clone(), f.operation));
        self.each.push((f.order, vec![(piece, f.operation)]));
    }

    /// `f` made nothing, and there is nothing of it to repeat.
    pub fn nothing(&mut self) {
        self.last = None;
    }

    /// `f` made these copies of what others did.
    pub fn copies(&mut self, f: &Feature, copies: Vec<Piece<P>>) {
        self.each.push((f.order, copies));
    }

    /// What `f` repeats, in the order it was made: the features it names, or
    /// the last one before it. None where that made nothing.
    pub fn repeated_by(&self, f: &Feature) -> Vec<Piece<P>> {
        match f.repeats() {
            None => Vec::new(),
            Some([]) => self.last.iter().cloned().collect(),
            Some(of) => self
                .each
                .iter()
                .filter(|(order, _)| of.contains(order))
                .flat_map(|(_, pieces)| pieces.iter().cloned())
                .collect(),
        }
    }
}
