//! Bounded Undo / Redo history stack for selection edits.

use crate::protocol::SelectionBox;

const MAX_HISTORY_LEN: usize = 256;

/// Undo / Redo / Reset stack tracking atomic selection edits.
#[derive(Debug, Clone)]
pub struct SelectionHistory {
    initial: SelectionBox,
    entries: Vec<SelectionBox>,
    cursor: usize,
}

impl SelectionHistory {
    /// Initializes history with the opening selection state.
    pub fn new(initial: SelectionBox) -> Self {
        Self {
            initial: initial.clone(),
            entries: vec![initial],
            cursor: 0,
        }
    }

    /// Returns the active selection at the current cursor.
    #[inline]
    pub fn current(&self) -> &SelectionBox {
        &self.entries[self.cursor]
    }

    /// Records a new selection state if it differs from the current entry.
    /// Truncates any redo branch beyond `cursor`.
    pub fn push(&mut self, mut next: SelectionBox) -> bool {
        next.normalize();
        if self.entries[self.cursor] == next {
            return false;
        }
        self.entries.truncate(self.cursor + 1);
        self.entries.push(next);
        if self.entries.len() > MAX_HISTORY_LEN {
            let overflow = self.entries.len() - MAX_HISTORY_LEN;
            self.entries.drain(0..overflow);
        }
        self.cursor = self.entries.len() - 1;
        true
    }

    #[inline]
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    #[inline]
    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Steps backward one entry and returns the restored selection.
    pub fn undo(&mut self) -> Option<SelectionBox> {
        if !self.can_undo() {
            return None;
        }
        self.cursor -= 1;
        Some(self.entries[self.cursor].clone())
    }

    /// Steps forward one entry and returns the restored selection.
    pub fn redo(&mut self) -> Option<SelectionBox> {
        if !self.can_redo() {
            return None;
        }
        self.cursor += 1;
        Some(self.entries[self.cursor].clone())
    }

    /// Pushes the initial selection as a new history entry so the reset itself can be undone.
    pub fn reset_to_initial(&mut self) -> Option<SelectionBox> {
        let init = self.initial.clone();
        if self.push(init.clone()) {
            Some(init)
        } else {
            None
        }
    }

    /// Returns `true` when the current selection differs from the initial state.
    #[inline]
    pub fn is_modified(&self) -> bool {
        self.current() != &self.initial
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_and_branch_truncation() {
        let s0 = SelectionBox::from_corners("overworld", [0, 60, 0], [16, 80, 16]);
        let s1 = SelectionBox::from_corners("overworld", [0, 60, 0], [32, 80, 16]);
        let s2 = SelectionBox::from_corners("overworld", [0, 60, 0], [32, 96, 32]);
        let s3 = SelectionBox::from_corners("the_nether", [-8, 32, -8], [8, 64, 8]);

        let mut h = SelectionHistory::new(s0.clone());
        assert!(!h.can_undo());
        assert!(!h.can_redo());
        assert!(!h.is_modified());

        // Duplicate push is ignored.
        assert!(!h.push(s0.clone()));
        assert!(h.push(s1.clone()));
        assert!(h.push(s2.clone()));
        assert!(h.can_undo());
        assert!(!h.can_redo());
        assert!(h.is_modified());

        assert_eq!(h.undo(), Some(s1.clone()));
        assert!(h.can_redo());
        assert_eq!(h.undo(), Some(s0.clone()));
        assert!(!h.can_undo());
        assert_eq!(h.undo(), None);

        assert_eq!(h.redo(), Some(s1.clone()));
        // Pushing a new branch clears s2 from redo.
        assert!(h.push(s3.clone()));
        assert!(!h.can_redo());
        assert_eq!(h.current(), &s3);

        // Reset is undoable.
        assert_eq!(h.reset_to_initial(), Some(s0.clone()));
        assert!(!h.is_modified());
        assert_eq!(h.undo(), Some(s3));
    }
}
