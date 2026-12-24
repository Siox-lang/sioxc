//! Constructor, conversion, function, and method call lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// The implementations of operator or hook `name` for an owner.
    pub(super) fn operator_impls(
        &self,
        name: &str,
        owner: ImplOwner,
    ) -> Option<&super::super::OperatorCandidates<'a>> {
        self.op_impls.get(name, owner)
    }

    /// The value of a lowered condition known at compile time.
    pub(super) fn constant_condition(&self, cond: &Expr) -> Option<bool> {
        match cond {
            Expr::Const(c) => Some(*c != 0),
            Expr::Canonical { value, .. } => {
                // Typed storage boundaries (`let f: integer = 0 - Self::low`)
                // fold through their layouts.
                let arena = self.source_values.borrow();
                crate::ir::arena_constant_integer_with_layouts(
                    *value,
                    &arena.ir.values,
                    &arena.ir.value_layouts,
                )
                .map(|c| c != 0)
            }
            _ => None,
        }
    }

    pub(super) fn constant_expr(&self, expression: &Expr) -> Option<i64> {
        match expression {
            Expr::Const(value) => Some(*value as i64),
            Expr::Canonical { value, .. } => self.constant_expr(&self.source_node(*value)),
            // A negative bound (`format'low` of `float<32, 23>`) is bound as
            // its negation.
            Expr::Unary { op: UnOp::Neg, rhs } => self.constant_expr(rhs)?.checked_neg(),
            // An integer fitted to its 64 bits (`let k: integer = v::length - 1`).
            Expr::Slice {
                base,
                hi: 63,
                lo: 0,
            } => self.constant_expr(base),
            Expr::Binary { op, lhs, rhs } => {
                let (left, right) = (self.constant_expr(lhs)?, self.constant_expr(rhs)?);
                match op {
                    BinOp::Add | BinOp::SAdd => left.checked_add(right),
                    BinOp::Sub | BinOp::SSub => left.checked_sub(right),
                    BinOp::Mul | BinOp::SMul => left.checked_mul(right),
                    BinOp::Div | BinOp::SDiv => left.checked_div(right),
                    BinOp::Shl => left.checked_shl(u32::try_from(right).ok()?),
                    BinOp::Shr | BinOp::AShr => left.checked_shr(u32::try_from(right).ok()?),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::consteval;

    #[test]
    fn enum_default_queries_borrow_original_owners_before_export_and_preserve_order() {
        let sources = [
            "module left;
             pub enum Code { First = 19, Last = 7 }
             pub enum Derived(Code);
             pub type Alias = Code;
             pub struct Record { pub value: Alias }
             const DIRECT: Code = Code();
             const ALIASED: Alias = Alias();
             const INHERITED: Derived = Derived();",
            "module right;
             pub enum Code { First = 31, Last = 11 }
             pub enum Derived(Code);
             pub type Alias = Code;
             pub struct Record { pub value: Alias }
             const DIRECT: Code = Code();
             const ALIASED: Alias = Alias();
             const INHERITED: Derived = Derived();",
        ];
        for reversed in [false, true] {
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
            if reversed {
                modules.reverse();
            }
            let resolved = crate::resolve::resolve(&mut modules, &mut sink);
            assert!(!sink.has_errors(), "{:?}", sink.diagnostics());
            let declarations =
                crate::resolve::declarations::DeclarationIndex::collect(&resolved, &modules);
            let values = std::sync::Arc::new(crate::types::enum_values::EnumValues::collect(
                &declarations,
            ));
            let mut lowering = Lowering::new(&mut sink, &resolved);
            lowering
                .free_fns
                .set_enum_values(std::sync::Arc::clone(&values));
            let constants = lowering.collect(&modules);
            assert!(lowering.explicit_defaults.is_empty());
            let expected_for = |declaration: &ast::ConstDecl| {
                let owner = resolved.declared(declaration.name.span).unwrap();
                let name = resolved.qualified_name(owner).unwrap();
                if name.starts_with("left::") {
                    19
                } else {
                    31
                }
            };

            let source = lowering.free_fns.constant_source();
            let discriminant = |value| match value {
                Ok(consteval::Value::Enum { discriminant, .. }) => discriminant,
                Ok(consteval::Value::Variant { owner, variant }) => {
                    values.value(owner, variant).unwrap()
                }
                other => panic!("an enum's default, not {other:?}"),
            };
            for (key, declaration) in &constants {
                let expected = expected_for(declaration);
                assert_eq!(
                    discriminant(consteval::evaluate_typed(
                        &declaration.value,
                        &declaration.ty,
                        &source,
                        0
                    )),
                    expected,
                    "{key:?} must use its own declaration's first member, not zero or the minimum"
                );
            }
            for module in &modules {
                for item in &module.items {
                    let ast::Item::Struct(record) = item else {
                        continue;
                    };
                    let key = lowering.free_fns.struct_decl_key(&record.name);
                    let expected = if key.starts_with("left::") { 19 } else { 31 };
                    let field = &record.fields[0].ty;
                    assert_eq!(
                        discriminant(consteval::evaluate_default(field, &source, 0)),
                        expected
                    );
                }
            }
            assert!(
                lowering.explicit_defaults.is_empty(),
                "queries add no cache"
            );
        }
    }
}
