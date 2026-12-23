//! Layout debugging: `--debug` outlines every block and graphic with its size.

use std::sync::atomic::{AtomicBool, Ordering};

static ANNOTATIONS: AtomicBool = AtomicBool::new(false);

/// Turns the visual overlay on or off. Called once at startup.
pub fn set_annotations(enabled: bool) {
    ANNOTATIONS.store(enabled, Ordering::Relaxed);
}

/// Returns `true` if the visual overlay is enabled.
pub fn are_annotations_enabled() -> bool {
    ANNOTATIONS.load(Ordering::Relaxed)
}
