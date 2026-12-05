//! The mode the key planes see, read from the real engine.

use super::mock_host::Harness;
use crate::controller::key_mode;
use vim_core::primitives::{Mode, Operator, VisualType};

#[test]
fn a_pending_operator_reads_as_operator_pending() {
    let mut h = Harness::new("one\ntwo\nthree");
    assert_eq!(key_mode(h.engine()), Mode::Normal);
    h.feed("d");
    assert_eq!(
        h.mode(),
        Mode::Normal,
        "the engine keeps the operator in its parser"
    );
    assert_eq!(
        key_mode(h.engine()),
        Mode::OperatorPending(Operator::Delete)
    );
    h.feed("<Esc>");
    assert_eq!(key_mode(h.engine()), Mode::Normal);
    h.feed("2y");
    assert_eq!(key_mode(h.engine()), Mode::OperatorPending(Operator::Yank));
}

#[test]
fn other_modes_read_as_the_engine_reports_them() {
    let mut h = Harness::new("one\ntwo");
    h.feed("v");
    assert_eq!(key_mode(h.engine()), Mode::Visual(VisualType::Char));
    h.feed("<Esc>i");
    assert_eq!(key_mode(h.engine()), Mode::Insert);
}
