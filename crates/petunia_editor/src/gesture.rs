//! Ownership of the Properties edit transaction.
//!
//! A drag or text edit of one Properties field is wrapped in one history
//! transaction. [`Gesture`] remembers which widget owns the open transaction so
//! that another widget (or a menu command) can never join it, and so that the
//! transaction is closed even when the owner stops being drawn (egui drops
//! focus silently then). It is generic over the widget id to stay testable
//! without egui.

/// What the caller must do with the history transaction after [`Gesture::start`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The widget already owns the open transaction.
    Keep,
    /// Open a transaction.
    Begin,
    /// Commit the previous owner's transaction, then open a new one.
    Switch,
}

#[derive(Clone, Copy, Debug)]
pub struct Gesture<I> {
    owner: Option<I>,
}

impl<I> Default for Gesture<I> {
    fn default() -> Self {
        Self { owner: None }
    }
}

impl<I: Copy + PartialEq> Gesture<I> {
    pub fn is_open(&self) -> bool {
        self.owner.is_some()
    }

    /// Widget `id` started a drag or gained focus.
    pub fn start(&mut self, id: I) -> Step {
        match self.owner.replace(id) {
            None => Step::Begin,
            Some(prev) if prev == id => Step::Keep,
            Some(_) => Step::Switch,
        }
    }

    /// Widget `id` reports that its drag or edit ended. True when the open
    /// transaction (owned by `id`) must be committed. A stale signal from a
    /// widget that does not own the transaction is ignored.
    pub fn stop(&mut self, id: I) -> bool {
        if self.owner == Some(id) {
            self.owner = None;
            true
        } else {
            false
        }
    }

    /// End of frame: `engaged(owner)` tells whether the owner still has focus
    /// or is being dragged. True when the transaction must be committed.
    pub fn sweep(&mut self, engaged: impl Fn(I) -> bool) -> bool {
        match self.owner {
            Some(o) if !engaged(o) => {
                self.owner = None;
                true
            }
            _ => false,
        }
    }

    /// Close unconditionally (before a menu command, quit, ...). True when a
    /// transaction was open.
    pub fn force_end(&mut self) -> bool {
        self.owner.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Editor;
    use petunia_core::math::Transform2D;

    #[test]
    fn states() {
        let mut g = Gesture::<u32>::default();
        assert_eq!(g.start(1), Step::Begin);
        assert_eq!(g.start(1), Step::Keep);
        assert_eq!(g.start(2), Step::Switch);
        // Field 1's stale lost-focus (true for two frames) does not end field 2's gesture.
        assert!(!g.stop(1));
        assert!(g.is_open());
        assert!(g.stop(2));
        assert!(!g.stop(2));
        assert!(!g.is_open());
    }

    #[test]
    fn sweep_closes_when_owner_stops_being_drawn() {
        let mut g = Gesture::<u32>::default();
        assert!(!g.sweep(|_| false), "nothing open");
        g.start(7);
        assert!(!g.sweep(|id| id == 7));
        assert!(g.sweep(|_| false));
        assert!(!g.is_open());
        g.start(3);
        assert!(g.force_end());
        assert!(!g.force_end());
    }

    /// Drive an `Editor` the way the Properties panel does.
    struct Panel {
        g: Gesture<u32>,
    }

    impl Panel {
        fn start(&mut self, e: &mut Editor, id: u32) {
            match self.g.start(id) {
                Step::Begin => e.begin_edit("Edit bone"),
                Step::Switch => {
                    e.end_edit();
                    e.begin_edit("Edit bone");
                }
                Step::Keep => {}
            }
        }
    }

    #[test]
    fn name_then_x_are_separate_undo_steps_and_menu_commands_do_not_join() {
        let mut e = Editor::new_project();
        let root = e.skeleton().unwrap().root_bone;
        let t0 = e.active_rest().unwrap().1;
        let name0 = e.skeleton().unwrap().bones[&root].name.clone();
        let rx = |e: &Editor| crate::pose::rest_2d(e.skeleton().unwrap(), root).unwrap().x;
        let mut p = Panel {
            g: Gesture::default(),
        };
        // Focus Name, rename, then drag X (Name keeps its stale lost_focus).
        p.start(&mut e, 1);
        e.rename_bone(root, "renamed".into());
        p.start(&mut e, 2);
        assert!(!p.g.stop(1));
        e.set_rest(
            root,
            Transform2D {
                x: t0.x + 5.0,
                ..t0
            },
        );
        assert!(p.g.stop(2));
        e.end_edit();
        // Menu command while another gesture is open: commit first.
        p.start(&mut e, 3);
        e.set_rest(
            root,
            Transform2D {
                x: t0.x + 9.0,
                ..t0
            },
        );
        if p.g.force_end() {
            e.end_edit();
        }
        e.add_bone();
        assert!(e.undo(), "add bone is its own step");
        assert_eq!(rx(&e), t0.x + 9.0);
        assert!(e.undo());
        assert_eq!(rx(&e), t0.x + 5.0);
        assert!(e.undo());
        assert_eq!(rx(&e), t0.x);
        assert!(e.undo(), "the rename was its own step");
        assert_eq!(e.skeleton().unwrap().bones[&root].name, name0);
    }
}
