//! How far detection is, and canceling it.

use std::cell::Cell;

/// A step of detection, in the order they come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Decoding the image, reducing it, making it gray.
    Reading,
    /// Finding its regions of each tone.
    Regions,
    /// Fitting the shapes to the regions.
    Fitting,
}

/// Where detection says how far it is, and is told to stop: it may run on a thread of its
/// own.
pub trait Progress {
    /// The step it is at, and how far it is in all (0 to 1).
    fn set(&self, step: Step, fraction: f32);
    /// Whether it should stop: it then fails with `Problem::Canceled`.
    fn is_canceled(&self) -> bool;
}

/// No progress shown, never canceled.
impl Progress for () {
    fn set(&self, _: Step, _: f32) {}

    fn is_canceled(&self) -> bool {
        false
    }
}

/// A [Progress] with the step it was last set to, so that a fraction can be set alone.
pub(crate) struct Steps<'a> {
    progress: &'a dyn Progress,
    step: Cell<Step>,
}

impl<'a> Steps<'a> {
    pub(crate) fn new(progress: &'a dyn Progress) -> Self {
        Self {
            progress,
            step: Cell::new(Step::Reading),
        }
    }

    /// The step it was last set to.
    pub(crate) fn step(&self) -> Step {
        self.step.get()
    }

    pub(crate) fn set(&self, step: Step, fraction: f32) {
        self.step.set(step);
        self.progress.set(step, fraction);
    }

    pub(crate) fn is_canceled(&self) -> bool {
        self.progress.is_canceled()
    }
}
