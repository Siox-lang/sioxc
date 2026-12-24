//! What the emitter knows of every process value of a design, found once.

use super::*;

/// Per-object facts, not a second hardware expression representation.
pub(in crate::llvm) struct HardwareValueFacts {
    pub(super) supported: ProcessValueSupport,
    pub(super) activity_sensitive: Vec<bool>,
}

impl HardwareValueFacts {
    pub(in crate::llvm) fn new(design: &Design) -> Self {
        Self {
            supported: supported_process_values(design),
            activity_sensitive: activity_sensitive_process_values(design),
        }
    }
}
