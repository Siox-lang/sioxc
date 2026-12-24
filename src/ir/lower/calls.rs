//! Constructor, conversion, function, and method call lowering.

use super::*;

impl<'a> Lowering<'a> {
    /// `T()` / `[T; N]()` — the nullary constructor: the structural `new()`
    /// default of a named type, the explicit spelling of the value an
    /// uninitialized signal already powers on to (§3.29), and the zero-argument
    /// member of the same `T(...)` family whose one-argument form `T(x)` is the
    /// conversion of §3.28. An enum uses its declared default or first variant; a
    /// numeric / vector / `Char` / `real` / kernel `integer` yields `0`; a
    /// struct yields its fields defaulted the same way. A declared constructor
    /// goes through source function dispatch instead of this derived default.
    /// (An array `[T; N]()` of a composite defaults through its per-element signal
    /// inits, not an expression value.)
    pub(super) fn lower_new(&self, callee: &ast::Expr, args: &[ast::Expr]) -> Option<Val> {
        if !args.is_empty() || self.free_fns.get(callee).is_some() {
            return None;
        }
        // A `new`/`default` the type declares is that function (#361).
        if matches!(callee, ast::Expr::Path(_)) && self.free_fns.get(callee).is_some() {
            return None;
        }
        // The head type name — a bare `T` or the family of a sized `[T; N]` (the
        // width is irrelevant to a zero default).
        let owner = match callee {
            ast::Expr::Path(p) => self.constructor_owner(p)?,
            ast::Expr::Index { base, .. } => match base.as_ref() {
                ast::Expr::Path(p) => self.type_path_owner(p)?,
                _ => return None,
            },
            _ => return None,
        };
        let enum_owner = self
            .free_fns
            .constant_source()
            .default_target(callee, &[])
            .and_then(|ty| self.free_fns.declarations().scalar_type_id(&ty))
            .or_else(|| match callee {
                // Retain the legacy enum::new constructor's original owner.
                ast::Expr::Path(path) => self.free_fns.enum_owner_id(path),
                _ => None,
            });
        if let Some(value) = enum_owner.and_then(|owner| self.source_type_default(owner)) {
            return Some(Val::Scalar(Expr::Const(value)));
        }
        if let Some(fields) = self.struct_default_leaves(owner.0, "") {
            return Some(Val::Fields(fields));
        }
        (self.is_family(owner)
            || ["integer", "Char", "real"]
                .iter()
                .any(|kernel| self.is_kernel(Some(owner), kernel)))
        .then_some(Val::Scalar(Expr::Const(0)))
    }

    /// A struct's derived default as flattened `(leaf-dotted-name, expr)` pairs
    /// (the shape `Val::Fields` assignment consumes), each field defaulted
    /// structurally and nested structs recursed. `None` for a non-aggregate (a
    /// scalar newtype like `struct unsigned : [Logic]`, which has no fields).
    pub(super) fn struct_default_leaves(
        &self,
        owner: DefId,
        prefix: &str,
    ) -> Option<Vec<(String, Expr)>> {
        let fields = self.raw_struct_fields_of(owner).filter(|f| !f.is_empty())?;
        let mut out = Vec::new();
        for (fname, fty) in fields {
            let path = if prefix.is_empty() {
                fname.clone()
            } else {
                format!("{prefix}.{fname}")
            };
            if let Some(value) = self
                .source_default_owner(&fty)
                .and_then(|owner| self.source_type_default(owner))
            {
                out.push((path, Expr::Const(value)));
                continue;
            }
            if let Some(h) = self.free_fns.type_head_id(&fty) {
                if let Some(nested) = self.struct_default_leaves(h, &path) {
                    out.extend(nested);
                    continue;
                }
            }
            out.push((path, Expr::Const(0)));
        }
        Some(out)
    }

    /// The implementations of operator or hook `name` for an owner.
    pub(super) fn operator_impls(
        &self,
        name: &str,
        owner: ImplOwner,
    ) -> Option<&super::super::OperatorCandidates<'a>> {
        self.op_impls.get(name, owner)
    }

    /// The type a conversion or constructor path names (`F(n)` with `use F =
    /// a::Foo`, `signed<8>(x)`, `integer(x)`), by its resolution.
    pub(super) fn type_path_owner(&self, path: &ast::Path) -> Option<ImplOwner> {
        Some((self.free_fns.type_path_id(path)?, None))
    }

    /// The type a constructor path names: [`Self::type_path_owner`], or the
    /// owner of `T::new` / `T::default`.
    pub(super) fn constructor_owner(&self, path: &ast::Path) -> Option<ImplOwner> {
        self.type_path_owner(path).or_else(|| {
            matches!(path.segments.last()?.text.as_str(), "default" | "new").then_some(())?;
            let owner = path.segments.get(path.segments.len().checked_sub(2)?)?;
            let id = self.resolved.resolved(owner.span)?;
            matches!(
                self.resolved.kind_of(id),
                Some(crate::resolve::DefKind::Enum | crate::resolve::DefKind::Struct)
            )
            .then_some((id, None))
        })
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

/// The most iterations a hardware function loop unrolls.
// ponytail: a fixed unroll cap; a longer loop leaves the call unlowered.
#[cfg(test)]
mod tests {
    use super::*;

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
             const INHERITED: Derived = Derived();
             const LEGACY: Code = Code::new();",
            "module right;
             pub enum Code { First = 31, Last = 11 }
             pub enum Derived(Code);
             pub type Alias = Code;
             pub struct Record { pub value: Alias }
             const DIRECT: Code = Code();
             const ALIASED: Alias = Alias();
             const INHERITED: Derived = Derived();
             const LEGACY: Code = Code::new();",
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

            for (key, declaration) in &constants {
                let expected = expected_for(declaration);
                let ast::Expr::Call { callee, .. } = &declaration.value else {
                    panic!("source constructor");
                };
                assert!(
                    matches!(lowering.lower_new(callee, &[]), Some(Val::Scalar(Expr::Const(value))) if value == expected),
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
                    let owner = resolved.declared(record.name.span).unwrap();
                    let fields = lowering.struct_default_leaves(owner, "").unwrap();
                    assert_eq!(fields.len(), 1);
                    assert_eq!(fields[0].0, "value");
                    assert!(matches!(fields[0].1, Expr::Const(value) if value == expected));
                }
            }
            assert!(
                lowering.explicit_defaults.is_empty(),
                "queries add no cache"
            );
        }
    }
}
