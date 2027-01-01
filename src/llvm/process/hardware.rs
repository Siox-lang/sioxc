//! What the emitter knows of every process value of a design, found once.

use super::*;

/// What the code of an object asks of its design.
#[derive(Default)]
pub(in crate::llvm) struct HardwareValueFacts {
    pub(super) supported: ProcessValueSupport,
    pub(super) activity_sensitive: Vec<bool>,
    /// The processes a commit runs itself.
    pub(in crate::llvm) wiring: siox::ir::wiring::WiringOrder,
}

impl HardwareValueFacts {
    pub(in crate::llvm) fn new(design: &Design) -> Self {
        Self {
            supported: supported_process_values(design),
            activity_sensitive: activity_sensitive_process_values(design),
            wiring: design.wiring_order(),
        }
    }
}
