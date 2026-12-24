//! Expression, operator, conversion, call, and attribute lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// Map a vector's declared index labels onto its zero-based positions.
    /// The right label is the lowest and the left the highest, whichever way the range
    /// runs: `unsigned<15..8>` stores label 8 in bit 0, `unsigned<0..7>`
    /// label 7 (VHDL; #853).
    pub(super) fn packed_positions(&self, path: &str) -> Option<Vec<(i64, u32)>> {
        if matches!(
            self.persisted_layout(path).map(|layout| &layout.kind),
            Some(LayoutKind::Array { .. })
        ) {
            return None;
        }
        let (left, right) = self.persisted_range(path)?;
        let low = left.min(right);
        let high = left.max(right);
        let signal = *self.locals.get(path)?;
        let count = self.out.signals[signal.0 as usize].width / self.signal_field(signal);
        let span = i128::from(high) - i128::from(low) + 1;
        if span != i128::from(count) {
            return None;
        }
        let range = crate::ir::LayoutRange { left, right };
        (low..=high)
            .map(|logical| {
                range
                    .bit_position(logical)
                    .map(|physical| (logical, physical))
            })
            .collect()
    }

    pub(super) fn alias_target(
        &self,
        path: &ast::Path,
    ) -> Option<(crate::resolve::DefId, &'a ast::Type)> {
        let owner = self
            .resolved
            .resolved(path.span)
            .or_else(|| self.resolved.declared(path.span))?;
        Some((owner, self.free_fns.declarations().alias_target(owner)?))
    }

    /// Resolve an exact `use` alias chain without looping on malformed
    /// cyclic declarations (which resolution diagnoses separately).
    pub(super) fn resolve_alias<'t>(&'t self, ty: &'t ast::Type) -> &'t ast::Type {
        let mut ty = ty;
        let mut seen = std::collections::HashSet::new();
        loop {
            let ast::Type::Path(path) = ty else {
                return ty;
            };
            let Some((owner, alias)) = self.alias_target(path) else {
                return ty;
            };
            if !seen.insert(owner) {
                return ty;
            };
            ty = alias;
        }
    }

    /// Whether a type resolves to the kernel builtin `expected` after alias
    /// expansion, by the declaration its head names: a user type spelled
    /// like the kernel is not it.
    pub(super) fn type_resolves_to(&self, ty: &ast::Type, expected: &str) -> bool {
        let Some(kernel) = self.resolved.builtin(expected) else {
            return false;
        };
        let mut ty = ty;
        let mut seen = std::collections::HashSet::new();
        loop {
            if self.free_fns.type_head_id(ty) == Some(kernel) {
                return true;
            }
            let ast::Type::Path(path) = ty else {
                return false;
            };
            let Some((owner, alias)) = self.alias_target(path) else {
                return false;
            };
            if !seen.insert(owner) {
                return false;
            };
            ty = alias;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowering_alias_queries_borrow_original_targets_and_keep_c_scalar_roles() {
        use std::fmt::Write as _;
        let mut provider =
            "module std::c_types; pub type Native = real; attr lang for Native = \"c_float\";"
                .to_string();
        for index in 0..96 {
            let target = if index == 0 {
                "Native".to_string()
            } else {
                format!("Link{}", index - 1)
            };
            writeln!(provider, "pub type Link{index} = {target};").unwrap();
        }
        let mut sources = [
            provider.as_str(),
            "module left; pub type Payload = std::c_types::Link95; pub type Chain = Payload;",
            "module right; pub type Payload = integer; pub type Chain = Payload;",
            "module client; use Imported = left::Chain;
             fn probe(a: Imported, b: right::Chain) {}",
        ];
        for _ in 0..2 {
            let mut sink = DiagnosticSink::new();
            let mut modules: Vec<_> = sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    crate::syntax::parse_module(
                        crate::diag::FileId(index as u32),
                        source,
                        &mut sink,
                    )
                })
                .collect();
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let alias = |module_name: &str, alias_name: &str| {
                modules
                    .iter()
                    .find(|module| {
                        module
                            .path
                            .segments
                            .iter()
                            .map(|part| part.text.as_str())
                            .collect::<Vec<_>>()
                            .join("::")
                            == module_name
                    })
                    .unwrap()
                    .items
                    .iter()
                    .find_map(|item| match item {
                        ast::Item::Using(using) => match &using.kind {
                            ast::UsingKind::Alias { name, ty, .. } if name.text == alias_name => {
                                Some((resolved.declared(name.span).unwrap(), ty))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .unwrap()
            };
            let function = modules
                .iter()
                .flat_map(|module| &module.items)
                .find_map(|item| match item {
                    ast::Item::Fn(function) => Some(function),
                    _ => None,
                })
                .unwrap();
            let mut lowering = Lowering::new(&mut sink, &resolved);
            lowering.collect(&modules);
            let (owner, target) = alias("left", "Chain");
            assert!(std::ptr::eq(
                lowering
                    .free_fns
                    .declarations()
                    .alias_target(owner)
                    .unwrap(),
                target
            ));
            let declaration_span = resolved.def(owner).unwrap().span.unwrap();
            let declaration_path = ast::Path {
                segments: vec![ast::Ident {
                    text: "Chain".into(),
                    span: declaration_span,
                }],
                span: declaration_span,
            };
            let (actual, borrowed) = lowering.alias_target(&declaration_path).unwrap();
            assert_eq!(actual, owner);
            assert!(std::ptr::eq(borrowed, target));
            assert!(lowering
                .free_fns
                .declarations()
                .alias_target(resolved.builtin("integer").unwrap())
                .is_none());
            for (parameter, module_name, terminal_module, terminal_name, scalar, width) in [
                (
                    &function.params[0],
                    "left",
                    "std::c_types",
                    "Native",
                    "real",
                    64,
                ),
                (
                    &function.params[1],
                    "right",
                    "right",
                    "Payload",
                    "integer",
                    64,
                ),
            ] {
                let ty = parameter.ty.as_ref().unwrap();
                let ast::Type::Path(path) = ty else {
                    panic!("source alias path")
                };
                let (actual, borrowed) = lowering.alias_target(path).unwrap();
                let (owner, target) = alias(module_name, "Chain");
                assert_eq!(actual, owner);
                assert!(std::ptr::eq(borrowed, target));
                assert!(std::ptr::eq(
                    lowering.resolve_alias(ty),
                    alias(terminal_module, terminal_name).1
                ));
                assert!(lowering.type_resolves_to(ty, scalar));
                assert!(!lowering
                    .type_resolves_to(ty, if scalar == "real" { "integer" } else { "real" }));
                let layout = lowering.source_layout(ty, &HashMap::new());
                assert_eq!(layout.packed_width(), Some(width));
                let LayoutKind::Scalar {
                    domain, nominal, ..
                } = &layout.kind
                else {
                    panic!("scalar alias layout");
                };
                assert_eq!(
                    domain,
                    if scalar == "real" {
                        &ScalarDomain::Real
                    } else {
                        &ScalarDomain::Integer
                    }
                );
                assert_eq!(
                    nominal.as_deref(),
                    (scalar == "real").then_some("std::ffi::c_float")
                );
                assert_eq!(
                    crate::ir::CScalar::of(ty, &resolved, |path| {
                        lowering.alias_target(path).map(|(_, target)| target)
                    }),
                    (scalar == "real").then_some(crate::ir::CScalar::Float)
                );
            }
            sources.reverse();
        }
    }

    #[test]
    fn lowering_alias_cycles_recover_without_hiding_unrelated_source_types() {
        let mut sink = DiagnosticSink::new();
        let mut modules = [crate::syntax::parse_module(
            crate::diag::FileId(0),
            "module cycles; type A = B; type B = A; type Good = integer;
             fn probe(cycle: A, healthy: Good) {}",
            &mut sink,
        )];
        let resolved = crate::resolve::resolve(&mut modules, &mut sink);
        let mut lowering = Lowering::new(&mut sink, &resolved);
        lowering.collect(&modules);
        let function = modules[0]
            .items
            .iter()
            .find_map(|item| match item {
                ast::Item::Fn(function) => Some(function),
                _ => None,
            })
            .unwrap();
        let cycle = function.params[0].ty.as_ref().unwrap();
        let recovered = lowering.resolve_alias(cycle);
        let ast::Type::Path(path) = recovered else {
            panic!("cycle recovery")
        };
        assert!(lowering.alias_target(path).is_some());
        assert!(!lowering.type_resolves_to(cycle, "integer"));
        assert_eq!(
            crate::ir::CScalar::of(cycle, &resolved, |path| lowering
                .alias_target(path)
                .map(|(_, target)| target)),
            None
        );
        assert!(lowering.type_resolves_to(function.params[1].ty.as_ref().unwrap(), "integer"));
        assert!(lowering
            .free_fns
            .declarations()
            .alias_cycle(cycle)
            .is_some());
    }
}
