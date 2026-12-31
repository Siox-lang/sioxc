//! Which package may write an `impl` of a trait: the trait's, or that of a type
//! it is for, as in Rust (E0117, E0210). `core` and `std` are one package, and
//! each library given with `--module` or `--extern` is one of its own.
//!
//! Two things are siox's. An operator's result is a trait argument here and an
//! associated type in Rust, so it is not looked at. And the text of
//! `BinaryOperator<"nxor", ..>` is part of the trait's name: one that no other
//! package implements is an operator of this package. `Assign` is the way out of
//! one's own type, so it may be for any type `T`.

use super::declarations::DeclarationIndex;
use super::{CrateIdentity, DefId, DefKind, ParameterKind, Resolved};
use crate::diag::{codes, Diagnostic, DiagnosticSink};
use crate::syntax::ast::{Expr, GenericArg, ImplDecl, Item, Module, Path, Type, Using, UsingKind};
use crate::syntax::pretty;
use std::collections::HashMap;

/// What the implementing type or a trait argument is to this package.
enum Place {
    /// A type it declares.
    Here,
    /// Declared elsewhere, or made of such: `integer`, `[T]`, `Option<Own>`.
    Elsewhere,
    /// Any type at all: a parameter of the `impl`.
    Any(String),
    /// A name that already has its error.
    Unknown,
}

/// An `impl` with its package.
struct Written<'a> {
    implementation: &'a ImplDecl,
    /// Where it stands.
    module: String,
    package: CrateIdentity,
    imported: bool,
}

struct Orphans<'a> {
    resolved: &'a Resolved,
    declarations: DeclarationIndex<'a>,
    identity: &'a CrateIdentity,
    /// The package of each module that declares something, a compiled one too.
    packages: HashMap<&'a str, &'a CrateIdentity>,
    /// By the trait and an operator's text.
    impls: HashMap<(DefId, Option<&'a str>), Vec<Written<'a>>>,
}

pub(super) fn check(
    resolved: &Resolved,
    modules: &[Module],
    identity: &CrateIdentity,
    sink: &mut DiagnosticSink,
) {
    let packages = (0u32..)
        .zip(resolved.defs())
        .filter_map(|(id, definition)| {
            let owner = &resolved.persistent_id(DefId(id))?.crate_identity;
            Some((definition.module.as_deref()?, owner))
        });
    let mut orphans = Orphans {
        resolved,
        declarations: DeclarationIndex::collect(resolved, modules),
        identity,
        packages: packages.collect(),
        impls: HashMap::new(),
    };
    for module in modules {
        for item in &module.items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            if let Some(name) = orphans.trait_name(implementation) {
                let module_name = path_name(&module.path);
                // A module of impls alone declares nothing.
                let package = match resolved.scope_ids.get(&implementation.span) {
                    Some(id) => shared(&id.crate_identity),
                    None => orphans.package(&module_name),
                };
                let written = Written {
                    implementation,
                    package,
                    module: module_name,
                    imported: resolved.is_imported(module),
                };
                orphans.impls.entry(name).or_default().push(written);
            }
        }
    }
    let mut refused: Vec<_> = (orphans.impls.iter())
        .flat_map(|(name, impls)| {
            let orphans = &orphans;
            (impls.iter())
                .filter(|written| !written.imported)
                .filter_map(move |written| orphans.refused(*name, impls, written))
        })
        .collect();
    refused.extend(orphans.impls.iter().filter_map(|((id, text), impls)| {
        let text = (*text)?;
        let name = format!("{}<\"{text}\">", resolved.def(*id)?.name);
        orphans.twice(*id, &name, impls, modules)
    }));
    refused.sort_by_key(|(span, _)| (span.file.0, span.start));
    refused.into_iter().for_each(|(_, error)| sink.emit(error));
}

/// `core` and `std` are one package.
fn shared(owner: &CrateIdentity) -> CrateIdentity {
    match owner.name.as_str() {
        "core" => CrateIdentity::new("std", ""),
        _ => owner.clone(),
    }
}

fn path_name(path: &Path) -> String {
    let segments: Vec<_> = path
        .segments
        .iter()
        .map(|part| part.text.as_str())
        .collect();
    segments.join("::")
}

impl<'a> Orphans<'a> {
    fn package(&self, module: &str) -> CrateIdentity {
        let owner = self.packages.get(module).copied();
        shared(owner.unwrap_or(self.identity))
    }

    /// The trait, with the text of `BinaryOperator<"nxor", ..>`.
    fn trait_name(&self, implementation: &'a ImplDecl) -> Option<(DefId, Option<&'a str>)> {
        let path = implementation.trait_.as_ref()?;
        let id = self.resolved.resolved(path.span)?;
        let id = self.resolved.canonical_lang_item(id);
        let operator = matches!(
            self.resolved.lang_of(id),
            Some("binary_operator" | "unary_operator" | "prefix" | "suffix")
        );
        let text = match implementation.trait_args.first() {
            Some(
                GenericArg::Positional(Expr::StrLit { text, .. })
                | GenericArg::Named {
                    value: Expr::StrLit { text, .. },
                    ..
                },
            ) if operator => Some(text.as_str()),
            _ => None,
        };
        Some((id, text))
    }

    fn refused(
        &self,
        (id, text): (DefId, Option<&str>),
        impls: &[Written<'a>],
        written: &Written<'a>,
    ) -> Option<(crate::diag::Span, Diagnostic)> {
        let own = &written.package;
        let implementation = written.implementation;
        let trait_ = self.resolved.def(id)?;
        let home = trait_.module.as_deref()?;
        if trait_.kind != DefKind::Trait || self.package(home) == *own {
            return None;
        }
        // A new operator. One that two libraries add is no fault of either.
        let known = |other: &Written<'a>| {
            super::is_library_module(&other.module)
                || (*own == self.package("") && other.package != *own)
        };
        if text.is_some() && !impls.iter().any(known) {
            return None;
        }
        let mut any = None;
        for ty in
            std::iter::once(implementation.target.clone()).chain(self.operands(id, implementation))
        {
            match self.place(&ty, own) {
                Place::Here | Place::Unknown => return None,
                Place::Elsewhere => {}
                // `From` for any type at all has an error of its own.
                Place::Any(_) if self.resolved.lang_of(id) == Some("from") => return None,
                // The way it names: `impl<T> Assign<Own<T>> for T`.
                Place::Any(_) if self.resolved.lang_of(id) == Some("assign") => {}
                Place::Any(name) => {
                    any = Some(name);
                    break;
                }
            }
        }
        let name = match text {
            Some(text) => format!("{}<\"{text}\">", trait_.name),
            None => trait_.name.clone(),
        };
        let owner = home.split("::").next()?;
        let message = match any {
            Some(parameter) => format!(
                "cannot implement `{name}`, a trait of `{owner}`, for every type `{parameter}`"
            ),
            None => format!(
                "cannot implement `{name}`, a trait of `{owner}`, for `{}`, which is not this package's",
                pretty::type_str(&implementation.target)
            ),
        };
        let span = implementation.trait_.as_ref()?.span;
        let mut error = Diagnostic::error(message)
            .with_code(codes::IMPL_COHERENCE)
            .at(span);
        // The one it would replace, or, of an operator's text, any.
        let target = self.head(&implementation.target);
        let others = || impls.iter().filter(|other| other.package != *own);
        let existing = others()
            .find(|other| target.is_some() && self.head(&other.implementation.target) == target)
            .or_else(|| others().find(|_| text.is_some()));
        if let Some(existing) = existing {
            error = error.label(
                existing.implementation.trait_.as_ref()?.span,
                format!("`{}` implements it here", existing.module),
            );
        }
        let help = "wrap the type in one of your own (`struct Own(..);`) and implement the trait \
                    for that, or declare a trait of your own";
        Some((span, error.help(help)))
    }

    /// Two libraries that each add one operator for the same operands: which of
    /// them an expression means, also in the libraries, is not known. Reported
    /// where this package uses the second.
    fn twice(
        &self,
        id: DefId,
        name: &str,
        impls: &[Written<'a>],
        modules: &[Module],
    ) -> Option<(crate::diag::Span, Diagnostic)> {
        let heads = |written: &Written<'a>| {
            let operands = self.operands(id, written.implementation);
            (std::iter::once(&written.implementation.target).chain(&operands))
                .map(|ty| self.head(ty))
                .collect::<Vec<_>>()
        };
        let any = |head: &DefId| self.resolved.parameter_kind(*head).is_some();
        let same = |one: &Option<DefId>, other: &Option<DefId>| {
            one == other || one.iter().chain(other).any(any)
        };
        let own = self.package("");
        let (first, second) = impls.iter().enumerate().find_map(|(position, second)| {
            let first = impls[..position].iter().find(|first| {
                first.package != second.package
                    && first.package != own
                    && second.package != own
                    && first.package.name != "std"
                    && (heads(first).iter().zip(&heads(second)))
                        .all(|(one, other)| same(one, other))
            })?;
            Some((first, second))
        })?;
        let uses = (modules.iter())
            .filter(|module| self.package(&path_name(&module.path)) == own)
            .flat_map(|module| &module.items)
            .find_map(|item| match item {
                Item::Using(Using {
                    kind: UsingKind::Import { base, .. },
                    span,
                    ..
                }) if self.package(&path_name(base)) == second.package => Some(*span),
                _ => None,
            });
        let at = |written: &Written<'a>| Some(written.implementation.trait_.as_ref()?.span);
        let span = uses.or_else(|| at(second))?;
        let [one, other] = [&first.package.name, &second.package.name];
        let error = Diagnostic::error(format!(
            "`{one}` and `{other}` both implement `{name}` for `{}`",
            pretty::type_str(&second.implementation.target)
        ))
        .with_code(codes::IMPL_COHERENCE)
        .at(span)
        .label(at(first)?, format!("in `{one}`"))
        .label(at(second)?, format!("in `{other}`"))
        .note("an operator means one thing in a program, so the two cannot be used together")
        .help("rename the operator in one of them, or implement it there for a type of its own");
        Some((span, error))
    }

    /// The types a trait is applied to, without an operator's `Out`.
    fn operands(&self, id: DefId, implementation: &ImplDecl) -> Vec<Type> {
        let operator = matches!(
            self.resolved.lang_of(id),
            Some(
                "add"
                    | "sub"
                    | "mul"
                    | "div"
                    | "rem"
                    | "shl"
                    | "shr"
                    | "and"
                    | "or"
                    | "not"
                    | "neg"
                    | "binary_operator"
                    | "unary_operator"
            )
        );
        let parameters = (self.declarations.trait_decl(id))
            .map_or(&[][..], |declared| declared.params.params.as_slice());
        let result = parameters.last().filter(|_| operator);
        (implementation.trait_args.iter().enumerate())
            .filter(|(position, argument)| match (result, argument) {
                (None, _) => true,
                (
                    Some(result),
                    GenericArg::Named { name, .. } | GenericArg::NamedType { name, .. },
                ) => result.name.text != name.text,
                _ => position + 1 != parameters.len(),
            })
            .filter_map(|(_, argument)| argument.as_type())
            .collect()
    }

    /// The type a type expression applies or indexes: `unsigned` of
    /// `unsigned<8>`. An array and a tuple have none.
    fn head(&self, ty: &Type) -> Option<DefId> {
        let ty = self.declarations.normalize_type(ty)?;
        let path = match ty.as_ref() {
            Type::Path(path) => path,
            Type::Generic { base, .. }
            | Type::Indexed {
                base, vector: true, ..
            } => match base.as_ref() {
                Type::Path(path) => path,
                _ => return None,
            },
            Type::View { view, .. } => view,
            _ => return None,
        };
        let id = self.resolved.resolved(path.span)?;
        Some(self.resolved.canonical_lang_item(id))
    }

    fn place(&self, ty: &Type, own: &CrateIdentity) -> Place {
        let known = |path: &Path| self.resolved.resolved(path.span).is_some();
        match ty {
            // The implementing type, which was looked at.
            Type::Path(path) if path_name(path) == "Self" => return Place::Elsewhere,
            Type::Path(path) if !known(path) => return Place::Unknown,
            _ => {}
        }
        let Some(id) = self.head(ty) else {
            return Place::Elsewhere;
        };
        let Some(definition) = self.resolved.def(id) else {
            return Place::Unknown;
        };
        if self.resolved.parameter_kind(id) == Some(ParameterKind::Type) {
            return Place::Any(definition.name.clone());
        }
        let nominal = matches!(
            definition.kind,
            DefKind::Struct | DefKind::View | DefKind::Enum | DefKind::Entity
        );
        match &definition.module {
            Some(module) if nominal && self.package(module) == *own => Place::Here,
            _ => Place::Elsewhere,
        }
    }
}
