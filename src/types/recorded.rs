//! What checking records about expressions, by span.
//!
//! A generic body is checked once by itself and once for each distinct
//! instantiation. The later stages read one table, in which what the
//! instantiations found is merged ([`Recorded::merge`]) where the body by itself
//! says nothing, whatever is checked first. What checking outside
//! any instantiation recorded stays readable apart from it: of a library's
//! body, that part is the same in every program.

use crate::diag::Span;
use std::collections::{HashMap, HashSet};

/// One table. It reads as the merged map.
pub(super) struct Recorded<V> {
    facts: HashMap<Span, V>,
    /// Where an instantiation changed `facts`: what checking outside
    /// instantiations recorded there, if anything.
    outside: HashMap<Span, Option<V>>,
    /// Spans two instantiations disagree on; `facts` leaves them out.
    conflicts: HashSet<Span>,
    /// One journal for each instantiation being checked: what `facts` held
    /// before it.
    journals: Vec<HashMap<Span, Option<V>>>,
}

impl<V> Default for Recorded<V> {
    fn default() -> Self {
        Recorded {
            facts: HashMap::new(),
            outside: HashMap::new(),
            conflicts: HashSet::new(),
            journals: Vec::new(),
        }
    }
}

impl<V> std::ops::Deref for Recorded<V> {
    type Target = HashMap<Span, V>;

    fn deref(&self) -> &Self::Target {
        &self.facts
    }
}

impl<V: Clone> Recorded<V> {
    pub(super) fn insert(&mut self, span: Span, value: V) {
        self.write(span, Some(value));
    }

    fn write(&mut self, span: Span, value: Option<V>) {
        let before = match value {
            Some(value) => self.facts.insert(span, value),
            None => self.facts.remove(&span),
        };
        match self.journals.last_mut() {
            Some(journal) => {
                journal.entry(span).or_insert(before);
            }
            None => {
                self.outside.remove(&span);
            }
        }
    }

    /// Change what is recorded at `span`, given what was: outside an
    /// instantiation, what an instantiation recorded there is changed apart.
    pub(super) fn update(&mut self, span: Span, change: impl Fn(Option<&V>) -> Option<V>) {
        let outside = match (self.journals.is_empty(), self.outside.get(&span)) {
            (true, Some(value)) => Some(change(value.as_ref())),
            _ => None,
        };
        let changed = change(self.facts.get(&span));
        self.write(span, changed);
        if let Some(outside) = outside {
            self.outside.insert(span, outside);
        }
    }

    /// Whether the body being checked has recorded anything at `span`.
    pub(super) fn has(&self, span: Span) -> bool {
        match self.outside.get(&span) {
            Some(outside) if self.journals.is_empty() => outside.is_some(),
            _ => self.facts.contains_key(&span),
        }
    }

    /// Take back what the body being checked recorded at `span`, which had
    /// nothing before. A fact of an instantiation stays.
    pub(super) fn forget(&mut self, span: Span, instantiated: bool) {
        if self.journals.is_empty() && instantiated {
            self.outside.insert(span, None);
        } else {
            self.write(span, None);
        }
    }

    /// Whether an instantiation is being checked.
    pub(super) fn instantiating(&self) -> bool {
        !self.journals.is_empty()
    }

    /// Start checking an instantiation.
    pub(super) fn enter(&mut self) {
        self.journals.push(HashMap::new());
    }

    /// End an instantiation, dropping what it recorded.
    pub(super) fn discard(&mut self) {
        for (span, before) in self.journals.pop().unwrap_or_default() {
            self.restore(span, before);
        }
    }

    /// Whether checking outside any instantiation recorded what is at `span`.
    fn is_own(&self, span: Span) -> bool {
        let instantiated = |journal: &HashMap<_, _>| journal.contains_key(&span);
        self.facts.contains_key(&span)
            && !self.outside.contains_key(&span)
            && !self.journals.iter().any(instantiated)
    }

    /// End an instantiation, keeping what it recorded as it stands.
    pub(super) fn accept(&mut self) {
        for (span, before) in self.journals.pop().unwrap_or_default() {
            let recorded = self.restore(span, before);
            if self.is_own(span) {
                continue;
            }
            let before = match recorded {
                Some(value) => self.facts.insert(span, value),
                None => self.facts.remove(&span),
            };
            self.changed(span, before);
        }
    }

    /// End an instantiation, keeping what it recorded where nothing else is.
    /// A fact it has another value for is dropped, for good.
    pub(super) fn merge(&mut self, usable: impl Fn(&V) -> bool, same: impl Fn(&V, &V) -> bool) {
        for (span, before) in self.journals.pop().unwrap_or_default() {
            let recorded = self.restore(span, before);
            let Some(recorded) = recorded.filter(|value| usable(value)) else {
                continue;
            };
            if self.conflicts.contains(&span) || self.is_own(span) {
                continue;
            }
            let merged = match self.facts.get(&span) {
                Some(existing) if same(existing, &recorded) => continue,
                Some(_) => {
                    self.conflicts.insert(span);
                    None
                }
                None => Some(recorded),
            };
            let before = match merged {
                Some(value) => self.facts.insert(span, value),
                None => self.facts.remove(&span),
            };
            self.changed(span, before);
        }
    }

    /// Put back what `span` held; what it held last.
    fn restore(&mut self, span: Span, before: Option<V>) -> Option<V> {
        match before {
            Some(value) => self.facts.insert(span, value),
            None => self.facts.remove(&span),
        }
    }

    /// Note, for the enclosing instantiation or the body itself, that an
    /// instantiation replaced `before`.
    fn changed(&mut self, span: Span, before: Option<V>) {
        self.journals
            .last_mut()
            .unwrap_or(&mut self.outside)
            .entry(span)
            .or_insert(before);
    }

    /// Go on from the table of the units before this one.
    pub(super) fn from_parts(facts: HashMap<Span, V>, outside: HashMap<Span, Option<V>>) -> Self {
        let conflicts = (outside.keys())
            .filter(|span| !facts.contains_key(span))
            .copied()
            .collect();
        Recorded {
            facts,
            outside,
            conflicts,
            journals: Vec::new(),
        }
    }

    /// The merged table, and what the instantiations changed in it.
    pub(super) fn into_parts(self) -> (HashMap<Span, V>, HashMap<Span, Option<V>>) {
        (self.facts, self.outside)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::FileId;

    fn span(at: u32) -> Span {
        Span::new(FileId(0), at..at + 1)
    }

    /// An instantiation's fact stands until another disagrees, then for good;
    /// an inner instantiation ends in the outer one; and the body's own facts
    /// stay as they were, recorded before or after.
    #[test]
    fn instantiations_merge_over_the_bodys_own_facts() {
        let mut table = Recorded::default();
        table.insert(span(0), 1);
        for (value, merged) in [(5, Some(5)), (5, Some(5)), (6, None), (5, None)] {
            table.enter();
            table.insert(span(0), 9);
            table.insert(span(1), value);
            table.enter();
            table.insert(span(4), 8);
            table.merge(|_| true, i32::eq);
            table.merge(|_| true, i32::eq);
            assert_eq!(table.get(&span(1)).copied(), merged);
            assert_eq!(table.get(&span(0)), Some(&1));
            assert!(!table.has(span(1)) && table.has(span(0)));
        }
        table.enter();
        table.insert(span(2), 3);
        table.discard();
        table.enter();
        table.insert(span(3), 4);
        table.accept();
        table.enter();
        table.insert(span(0), 9);
        table.insert(span(5), 9);
        table.accept();
        table.insert(span(5), 5);
        let (facts, outside) = table.into_parts();
        let own = [(span(0), 1), (span(5), 5)];
        let added = [(span(3), 4), (span(4), 8)];
        assert_eq!(facts, own.into_iter().chain(added).collect());
        let added = [1, 3, 4].map(|at| (span(at), None));
        assert_eq!(outside, HashMap::from(added));
    }
}
