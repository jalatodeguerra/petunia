//! Per-user selection (view state, never stored in the `Document`).

use std::collections::BTreeSet;

use petunia_core::id::BoneId;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub bones: BTreeSet<BoneId>,
    /// Last clicked bone, shown in the Properties panel.
    pub active: Option<BoneId>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    pub fn contains(&self, b: BoneId) -> bool {
        self.bones.contains(&b)
    }

    pub fn clear(&mut self) {
        self.bones.clear();
        self.active = None;
    }

    /// Replace the selection with one bone.
    pub fn set_only(&mut self, b: BoneId) {
        self.bones.clear();
        self.bones.insert(b);
        self.active = Some(b);
    }

    /// Shift-click: toggle membership. A newly added bone becomes active.
    pub fn toggle(&mut self, b: BoneId) {
        if self.bones.remove(&b) {
            if self.active == Some(b) {
                self.active = self.bones.iter().next_back().copied();
            }
        } else {
            self.bones.insert(b);
            self.active = Some(b);
        }
    }

    pub fn select_all(&mut self, all: impl IntoIterator<Item = BoneId>) {
        self.bones = all.into_iter().collect();
        if self.active.is_none_or(|a| !self.bones.contains(&a)) {
            self.active = self.bones.iter().next().copied();
        }
    }

    /// Drop bones that no longer exist (after undo, load, ...).
    pub fn retain_existing(&mut self, exists: impl Fn(BoneId) -> bool) {
        self.bones.retain(|b| exists(*b));
        if self.active.is_some_and(|a| !self.bones.contains(&a)) {
            self.active = self.bones.iter().next().copied();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> BoneId {
        BoneId::from_u64(n)
    }

    #[test]
    fn toggle_and_set() {
        let mut s = Selection::default();
        s.set_only(id(1));
        s.toggle(id(2));
        assert!(s.contains(id(1)) && s.contains(id(2)));
        assert_eq!(s.active, Some(id(2)));
        s.toggle(id(2));
        assert_eq!(s.active, Some(id(1)));
        s.toggle(id(1));
        assert!(s.is_empty() && s.active.is_none());
    }

    #[test]
    fn retain() {
        let mut s = Selection::default();
        s.select_all([id(1), id(2)]);
        s.active = Some(id(2));
        s.retain_existing(|b| b == id(1));
        assert_eq!(s.active, Some(id(1)));
    }
}
