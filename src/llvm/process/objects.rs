//! The tables of what a tool sees of a design that it drives
//! (`runtime/serve.h`): the instances and other scopes of the block, and a
//! value for each scalar and vector in them. Without such a tool there are
//! none.

use super::metadata::{flattened, hidden_signals, wave_guards};
use super::*;
use siox::ir::{LayoutDirection, OutsideKind, ServedInstance};

/// The block a tool drives, in the design of the generated test.
pub(super) struct ServedBlock<'d> {
    path: String,
    name: &'d str,
}

impl ServedBlock<'_> {
    /// Whether the signal at `path` is one of the block's.
    pub(super) fn shows(&self, path: &str) -> bool {
        (path.strip_prefix(&self.path)).is_some_and(|rest| rest.starts_with('.'))
    }

    /// `path` as the block has it, which is its root.
    pub(super) fn own_name(&self, path: &str) -> String {
        format!("{}{}", self.name, &path[self.path.len()..])
    }
}

/// The block of `design` if it is one that tools drive.
pub(super) fn served_block(design: &Design) -> Option<ServedBlock<'_>> {
    let block = design.outside.as_ref()?;
    block.served.as_ref()?;
    Some(ServedBlock {
        path: siox::cosim::block_path(),
        name: &block.name,
    })
}

/// How a value is kept and shown, numbered as in `runtime/serve.h`.
#[derive(Clone, Copy)]
enum Kind {
    /// A character of a list for each element.
    Symbols = OutsideKind::Symbols as isize,
    /// A whole number of 64 bits.
    Integer = OutsideKind::Integer as isize,
    Real = OutsideKind::Real as isize,
    /// One of the named values in the list.
    Enum,
    /// A whole number whose range fits in 32 bits.
    Small,
}

/// Where a value is: its lowest bit in a signal, and that of its codes.
#[derive(Clone, Copy)]
struct Place {
    signal: u32,
    low: u32,
    codes: Option<(u32, u32)>,
}

struct Object {
    scope: u32,
    name: String,
    kind: Kind,
    place: Place,
    elements: u32,
    field: u32,
    vector: bool,
    /// The labels of the highest and the lowest element of a vector, or the
    /// least and the greatest value of a whole number.
    bounds: (i64, i64),
    signed: bool,
    symbols: String,
    /// The name of its enum or its family of vectors, or empty.
    named: String,
    guards: Vec<(u32, u64)>,
}

#[derive(Default)]
struct Objects {
    scopes: HashMap<String, u32>,
    scope_names: Vec<String>,
    scope_parents: Vec<u32>,
    scope_entities: Vec<String>,
    all: Vec<Object>,
}

impl Objects {
    /// The scope at `path`, and those around it, which come before it.
    fn scope(&mut self, path: &str) -> u32 {
        if let Some(&known) = self.scopes.get(path) {
            return known;
        }
        let (parent, name) = match path.rsplit_once('.') {
            Some((parent, name)) => (self.scope(parent), name),
            None => (u32::MAX, path),
        };
        let id = self.scope_names.len() as u32;
        self.scope_names.push(name.to_owned());
        self.scope_parents.push(parent);
        self.scope_entities.push(String::new());
        self.scopes.insert(path.to_owned(), id);
        id
    }

    /// The values in one of `layout` at `path`.
    fn add(&mut self, design: &Design, layout: &SourceLayout, path: &str, place: Place) {
        if let (Some((element, field)), LayoutKind::Packed { width, range, .. }) =
            (composite_element(layout), &layout.kind)
        {
            let Some(range) = range else { return };
            let leaves = element_leaves(design, element);
            for position in (0..width / field).rev() {
                let (_, lowest) = ElementSpan::one(position, field).bits();
                for leaf in &leaves {
                    let low = place.low + lowest + leaf.offset;
                    let codes = leaf.codes.then_some((place.signal, low + leaf.value));
                    let label = range.label_of_bit(position);
                    let path = format!("{path}[{label}]{}", leaf.path);
                    let place = Place {
                        low,
                        codes,
                        ..place
                    };
                    self.add(design, &leaf.layout, &path, place);
                }
            }
            return;
        }
        let bits = |width: u32| (Kind::Symbols, width, 1, "01".to_owned());
        let mut bounds = None;
        let mut numbers = (0, 0);
        let mut signed = false;
        let mut named = "";
        let (kind, elements, field, symbols) = match &layout.kind {
            LayoutKind::Scalar {
                width,
                domain,
                value_range,
                ..
            } => match domain {
                ScalarDomain::Integer | ScalarDomain::Natural => {
                    let fits = |bound: i64| i32::try_from(bound).is_ok();
                    let small = value_range.is_some_and(|(low, high)| fits(low) && fits(high));
                    numbers = match (value_range, domain) {
                        (Some((one, other)), _) => (*one.min(other), *one.max(other)),
                        (None, ScalarDomain::Natural) => (0, i64::MAX),
                        _ => (i64::MIN, i64::MAX),
                    };
                    // One that is never below zero has no bit for a sign.
                    signed = numbers.0 < 0;
                    let kind = if small { Kind::Small } else { Kind::Integer };
                    (kind, 1, *width, String::new())
                }
                ScalarDomain::Real => (Kind::Real, 1, *width, String::new()),
                ScalarDomain::Enum(of) => {
                    named = of;
                    let (kind, symbols) = enum_values(design, of);
                    (kind, 1, *width, symbols)
                }
                _ => {
                    bounds = (*width > 1).then(|| (i64::from(*width) - 1, 0));
                    bits(*width)
                }
            },
            LayoutKind::Packed {
                width,
                field,
                range: Some(range),
                element_enum,
                family,
                signed: number,
                ..
            } if *width > 0 => {
                let elements = width / field;
                let (kind, symbols) = match element_enum {
                    Some(of) => enum_values(design, of),
                    None => (Kind::Symbols, "01".to_owned()),
                };
                if matches!(kind, Kind::Enum) {
                    for position in (0..elements).rev() {
                        let (_, low) = ElementSpan::one(position, *field).bits();
                        let path = format!("{path}[{}]", range.label_of_bit(position));
                        let low = place.low + low;
                        let place = Place { low, ..place };
                        self.push(&path, |scope, name| Object {
                            scope,
                            name,
                            kind,
                            place,
                            elements: 1,
                            field: *field,
                            vector: false,
                            bounds: (0, 0),
                            signed: false,
                            symbols: symbols.clone(),
                            named: element_enum.clone().unwrap_or_default(),
                            guards: Vec::new(),
                        });
                    }
                    return;
                }
                bounds = Some((range.label_of_bit(elements - 1), range.label_of_bit(0)));
                signed = *number;
                named = family;
                (kind, elements, *field, symbols)
            }
            _ => return,
        };
        self.push(path, |scope, name| Object {
            scope,
            name,
            kind,
            place,
            elements,
            field,
            vector: bounds.is_some(),
            bounds: bounds.unwrap_or(numbers),
            signed,
            symbols,
            named: named.to_owned(),
            guards: Vec::new(),
        });
    }

    fn push(&mut self, path: &str, object: impl FnOnce(u32, String) -> Object) {
        let (scope, name) = path.rsplit_once('.').expect("a signal of the block");
        let scope = self.scope(scope);
        self.all.push(object(scope, name.to_owned()));
    }
}

/// How the values of an enum are shown, and the list of them: a character for
/// each code, or `Name=code:number` with a blank between.
fn enum_values(design: &Design, owner: &str) -> (Kind, String) {
    if let Some(symbols) = design.outside_symbols(owner) {
        return (Kind::Symbols, symbols);
    }
    let mut values: Vec<_> = (design.enum_syms.get(owner).into_iter().flatten())
        .map(|(code, name)| {
            let number = design.enum_number(owner, *code) as i64;
            (*code, format!("{name}={code}:{number}"))
        })
        .collect();
    values.sort();
    let values: Vec<_> = values.into_iter().map(|(_, text)| text).collect();
    (Kind::Enum, values.join(" "))
}

/// The signals, those of an instance in the order of their declarations: the
/// design has the elements of its arrays after everything else.
fn as_declared<'d>(
    design: &'d Design,
    instances: &[ServedInstance],
) -> Vec<(u32, &'d siox::ir::Signal)> {
    let paths: std::collections::HashSet<_> =
        instances.iter().map(|all| all.path.as_str()).collect();
    let mut seen = HashMap::new();
    let mut signals: Vec<_> = (0u32..)
        .zip(&design.signals)
        .map(|(id, signal)| {
            let mut owner = signal.path.as_str();
            while !paths.contains(owner) {
                owner = owner.rsplit_once('.').map_or("", |(outer, _)| outer);
                if owner.is_empty() {
                    break;
                }
            }
            let next = seen.len();
            let instance = *seen.entry(owner).or_insert(next);
            (instance, signal.declaration_span.start, id, signal)
        })
        .collect();
    signals.sort_by_key(|&(instance, start, id, _)| (instance, start, id));
    let sorted = signals.into_iter();
    sorted.map(|(_, _, id, signal)| (id, signal)).collect()
}

/// Write the tables of the block `name`, whose `instances` have these entities.
pub(super) fn emit_objects<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    name: &str,
    instances: &[ServedInstance],
) {
    let block = served_block(design).expect("a block that tools drive");
    let hidden = hidden_signals(design);
    let ids: HashMap<&str, u32> = (0u32..)
        .zip(&design.signals)
        .map(|(id, signal)| (signal.path.as_str(), id))
        .collect();
    let mut objects = Objects::default();
    objects.scope(name);
    for (id, signal) in as_declared(design, instances) {
        if hidden.contains(&id) || !block.shows(&signal.path) {
            continue;
        }
        let Some(layout) = design.source_layouts.get(&signal.path) else {
            continue;
        };
        let stored = design.stored(SignalId(id));
        let codes = (design.meta_of.get(&id)).or_else(|| design.meta_of.get(&stored.0));
        let place = Place {
            signal: stored.0,
            low: 0,
            codes: codes.map(|&codes| (design.stored(SignalId(codes)).0, 0)),
        };
        let first = objects.all.len();
        objects.add(design, layout, &block.own_name(&signal.path), place);
        let guards = wave_guards(design, &ids, &signal.path);
        for object in &mut objects.all[first..] {
            object.guards = guards.clone();
        }
    }
    let mut ports = Vec::new();
    for instance in instances {
        let path = &instance.path;
        if path == &block.path || block.shows(path) {
            let scope = objects.scope(&block.own_name(path)) as usize;
            objects.scope_entities[scope] = instance.entity.clone();
            ports.resize(ports.len().max(scope + 1), Vec::new());
            ports[scope] = instance.ports.clone();
        }
    }
    ports.resize(objects.scope_names.len(), Vec::new());
    write_ports(context, module, &ports);
    write_tables(context, module, design, name, &objects);
}

/// Write the ports of each scope.
fn write_ports<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    ports: &[Vec<(String, Option<LayoutDirection>)>],
) {
    let (offsets, ports) = flattened(ports);
    let (names, directions): (Vec<_>, Vec<_>) = ports.into_iter().unzip();
    let directions: Vec<_> = (directions.into_iter())
        .map(|direction| match direction {
            None => 0,
            Some(LayoutDirection::In) => 1,
            Some(LayoutDirection::Out) => 2,
            Some(LayoutDirection::InOut) => 3,
        })
        .collect();
    u32_table(context, module, "sx_scope_port_offsets", &offsets);
    string_table(context, module, "sx_port_names", "sx.port_names", &names);
    u32_table(context, module, "sx_port_directions", &directions);
}

fn write_tables<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    design: &Design,
    name: &str,
    objects: &Objects,
) {
    let texts = |table: &str, values: &[String]| {
        let private = format!("sx.{table}");
        string_table(context, module, &format!("sx_{table}"), &private, values);
    };
    let all = &objects.all;
    let numbers = |table: &str, of: &dyn Fn(&Object) -> u32| {
        let values: Vec<_> = all.iter().map(of).collect();
        u32_table(context, module, &format!("sx_object_{table}"), &values);
    };
    public_string(context, module, "sx_outside_name", name);
    let version = env!("CARGO_PKG_VERSION");
    public_string(context, module, "sx_compiler_version", version);
    let scopes = objects.scope_names.len() as u32;
    u32_global(context, module, "sx_scope_count", scopes);
    u32_table(context, module, "sx_scope_parents", &objects.scope_parents);
    texts("scope_names", &objects.scope_names);
    texts("scope_entities", &objects.scope_entities);
    u32_global(context, module, "sx_object_count", all.len() as u32);
    let names: Vec<_> = all.iter().map(|object| object.name.clone()).collect();
    texts("object_names", &names);
    let symbols: Vec<_> = all.iter().map(|object| object.symbols.clone()).collect();
    texts("object_symbols", &symbols);
    let types: Vec<_> = all.iter().map(|object| object.named.clone()).collect();
    texts("object_types", &types);
    numbers("scopes", &|object| object.scope);
    numbers("kinds", &|object| object.kind as u32);
    numbers("signals", &|object| object.place.signal);
    numbers("lows", &|object| object.place.low);
    numbers("companions", &|object| {
        object.place.codes.map_or(u32::MAX, |(signal, _)| signal)
    });
    numbers("companion_lows", &|object| {
        object.place.codes.map_or(0, |(_, low)| low)
    });
    numbers("elements", &|object| object.elements);
    numbers("fields", &|object| object.field);
    numbers("vectors", &|object| u32::from(object.vector));
    let bounds = all.iter().map(|object| object.bounds);
    let (lefts, rights): (Vec<_>, Vec<_>) = bounds
        .map(|(left, right)| (left as u64, right as u64))
        .unzip();
    u64_table(context, module, "sx_object_lefts", &lefts);
    u64_table(context, module, "sx_object_rights", &rights);
    let wired = design.wired_signals();
    numbers("wired", &|object| {
        u32::from(wired.contains(&object.place.signal))
    });
    numbers("signed", &|object| u32::from(object.signed));
    let guards: Vec<_> = all.iter().map(|object| object.guards.clone()).collect();
    let (offsets, guards) = flattened(&guards);
    let (tags, values): (Vec<_>, Vec<_>) = guards.into_iter().unzip();
    u32_table(context, module, "sx_object_guard_offsets", &offsets);
    u32_table(context, module, "sx_object_guard_tags", &tags);
    u64_table(context, module, "sx_object_guard_values", &values);
    let widths: Vec<_> = design.signals.iter().map(|signal| signal.width).collect();
    u32_global(
        context,
        module,
        "sx_object_signal_count",
        widths.len() as u32,
    );
    u32_table(context, module, "sx_object_signal_widths", &widths);
}
