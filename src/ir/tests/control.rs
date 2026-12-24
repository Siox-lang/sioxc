//! Edge lowering and priority-condition tests.

use super::*;

#[test]
/// `clk.rising()` lowers to `Event`/`Old`/`Current` rather than a dedicated
/// edge node.
fn rising_lowers_to_event_old_current() {
    let d = lower_src(COUNTER);
    let clk = SignalId(
        d.signals
            .iter()
            .position(|s| s.path == "H.dut.clk")
            .unwrap() as u32,
    );
    // clk.rising() reads the clock's event, its old value and its current
    // one, as values of their own.
    for state in [
        ProcessSignalState::Event,
        ProcessSignalState::Old,
        ProcessSignalState::Current,
    ] {
        assert!(
            d.process_ir.values.iter().any(|value| matches!(
                &value.kind,
                ProcessValueKind::Signal { signals, state: read } if signals == &[clk] && *read == state
            )),
            "no {state:?} read of the clock"
        );
    }
}
