//! The logic tables of `std`, kept from one build to the next.
//!
//! What an operator of `Logic` gives for each pair of values is what its body in `std`
//! computes, 81 runs for each operator. The result is the same in every program that
//! does not add operators of its own to the type.

use std::collections::{HashMap, HashSet};

use super::LogicEncoding;
use crate::diag::FileId;

/// What an operator gives for each operand, or pair of them.
type Results<K> = Vec<(K, u64)>;

/// One logic enum's tables, over the numbers its source gives the values, sorted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogicTable {
    /// The module and name of the enum.
    pub(crate) owner: String,
    /// Each value, its bit and its `to_x01`.
    pub(crate) values: Vec<(u64, (bool, u64))>,
    pub(crate) binary: Vec<u64>,
    pub(crate) unknown: Vec<u64>,
    pub(crate) high_impedance: Vec<u64>,
    pub(crate) binary_ops: Vec<(String, Results<(u64, u64)>)>,
    pub(crate) unary_ops: Vec<(String, Results<u64>)>,
}

/// The tables that earlier builds computed, and what this one adds.
#[derive(Default)]
pub(crate) struct LogicTables {
    /// The files of `core` and `std`. Without them, nothing is kept.
    pub(crate) files: HashSet<FileId>,
    pub(crate) known: Vec<LogicTable>,
    /// Whether `known` has one that this build computed.
    pub(crate) added: bool,
}

fn sorted<T: Ord + Clone>(items: &HashSet<T>) -> Vec<T> {
    let mut items: Vec<_> = items.iter().cloned().collect();
    items.sort();
    items
}

fn entries<K: Ord + Clone, V: Clone>(table: &HashMap<K, V>) -> Vec<(K, V)> {
    let mut entries: Vec<_> = (table.iter())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    entries
}

impl LogicTables {
    pub(crate) fn get(&self, owner: &str) -> Option<LogicEncoding> {
        let table = self.known.iter().find(|table| table.owner == owner)?;
        let set = |items: &[u64]| items.iter().copied().collect();
        let values = || table.values.iter().copied();
        Some(LogicEncoding {
            value_bits: values().map(|(value, (bit, _))| (value, bit)).collect(),
            binary: set(&table.binary),
            unknown: set(&table.unknown),
            high_impedance: set(&table.high_impedance),
            x01: values().map(|(value, (_, x01))| (value, x01)).collect(),
            binary_ops: (table.binary_ops.iter())
                .map(|(symbol, table)| (symbol.clone(), table.iter().copied().collect()))
                .collect(),
            unary_ops: (table.unary_ops.iter())
                .map(|(symbol, table)| (symbol.clone(), table.iter().copied().collect()))
                .collect(),
        })
    }

    pub(crate) fn add(&mut self, owner: String, encoding: &LogicEncoding) {
        self.known.push(LogicTable {
            owner,
            values: entries(&encoding.value_bits)
                .into_iter()
                .map(|(value, bit)| (value, (bit, encoding.x01[&value])))
                .collect(),
            binary: sorted(&encoding.binary),
            unknown: sorted(&encoding.unknown),
            high_impedance: sorted(&encoding.high_impedance),
            binary_ops: (entries(&encoding.binary_ops).into_iter())
                .map(|(symbol, table)| (symbol, entries(&table)))
                .collect(),
            unary_ops: (entries(&encoding.unary_ops).into_iter())
                .map(|(symbol, table)| (symbol, entries(&table)))
                .collect(),
        });
        self.added = true;
    }
}
