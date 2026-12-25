//! What a compiled library holds of [`Resolved`]. A child of `resolve`, whose
//! tables are private to it.

use super::*;
use crate::library::wire::{wire, Reader, Table, Writer};
use crate::library::Damage;

wire! {
    tables Resolved {
        persistent, scope_ids, body_bindings, defs, qualified, uses, variant_owner_overrides,
        enum_variants, builtins, declarations, parameter_kinds, definition_parameters,
        view_groups, ports, lang, lang_of, builtin_attrs, entity_aliases, implicit_fields,
        attribute_accesses, tuple_structs, imported,
    }
    struct DefInfo { name, module, kind, is_pub, span, parent }
    enum DefKind {
        Builtin, Struct, View, Enum, EnumVariant, Entity, Trait, Const, Fn, TypeAlias, Attr,
        Param, Local,
    }
    enum ParameterKind { Type, Value }
    enum BindingOwner { Function(owner), Process(span) }

    struct CrateIdentity { name, metadata }
    struct PersistentDefId { crate_identity, path }
    enum DefinitionPath {
        Implementation { module, disambiguator }, AnonymousProcess { implementation, index },
        Named { module, namespace, name, parent, backing }, GenericParameter { owner, index },
    }
    enum DefinitionNamespace { Type, Value, Attribute, Builtin }
}

impl Table for ImportedFiles {
    fn write_own(&self, _: &mut Writer<'_>) {}
    fn read_own(_: &mut Reader<'_>) -> Result<Self, Damage> {
        Ok(Self::default())
    }
    fn append(&mut self, _: Self) {}
}

impl Resolved {
    /// Add what a library declares; its definitions are numbered after these.
    pub(crate) fn append(&mut self, library: Self) {
        // Definitions made after resolution have no persistent identity.
        self.persistent.resize(self.defs.len(), None);
        Table::append(self, library);
    }
}
