//! Source-preserving type and aggregate layout metadata.

/// An inclusive source range in written order. `left > right` is descending;
/// layout never sorts the endpoints because direction is observable through
/// the language's range attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayoutRange {
    /// The written left bound, which may exceed `right` for a descending
    /// range such as `31..0`.
    pub left: i64,
    /// The written right bound.
    pub right: i64,
}

impl LayoutRange {
    /// Number of positions in the inclusive range, checked without converting
    /// either endpoint to an unsigned host integer first.
    pub fn len(self) -> Option<u64> {
        u64::try_from((i128::from(self.left) - i128::from(self.right)).unsigned_abs())
            .ok()?
            .checked_add(1)
    }

    /// Whether the range covers no elements. A written range always covers at
    /// least one, so this is always false; it exists so consumers can ask.
    pub fn is_empty(self) -> bool {
        false
    }

    /// Whether the range counts upward (`0..7`) rather than downward (`7..0`).
    pub fn ascending(self) -> bool {
        self.left <= self.right
    }

    /// Label of an element in declaration order, including negative labels.
    pub(crate) fn label_at(self, offset: usize) -> Option<i64> {
        let offset = u64::try_from(offset).ok()?;
        if offset > self.left.abs_diff(self.right) {
            return None;
        }
        if self.ascending() {
            self.left.checked_add_unsigned(offset)
        } else {
            self.left.checked_sub_unsigned(offset)
        }
    }

    /// A packed label's bit position: the right index is the LSB and the
    /// left the MSB, whichever way the range runs (VHDL; #853).
    pub fn bit_position(self, label: i64) -> Option<u32> {
        let (low, high) = (self.left.min(self.right), self.left.max(self.right));
        (low..=high)
            .contains(&label)
            .then(|| u32::try_from(label.abs_diff(self.right)).ok())?
    }

    /// The label of the element at a bit position.
    pub fn label_of_bit(self, bit: u32) -> i64 {
        if self.ascending() {
            self.right - i64::from(bit)
        } else {
            self.right + i64::from(bit)
        }
    }
}

/// Elements of a packed value, from position `left` to `right` as they are
/// written: position 0 is the lowest. `left < right` is a slice against the
/// declared direction, whose first element still becomes the highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ElementSpan {
    /// The position of the first element.
    pub left: u32,
    /// The position of the last element.
    pub right: u32,
    /// The bits each element takes.
    pub field: u32,
}

impl ElementSpan {
    /// The element at `position` alone.
    pub fn one(position: u32, field: u32) -> Self {
        Self {
            left: position,
            right: position,
            field,
        }
    }

    /// How many elements there are.
    pub fn count(self) -> u32 {
        self.left.abs_diff(self.right) + 1
    }

    /// The bits they take together.
    pub fn width(self) -> u32 {
        self.count() * self.field
    }

    /// The highest and the lowest bit they take.
    pub fn bits(self) -> (u32, u32) {
        let lo = self.left.min(self.right) * self.field;
        (lo + self.width() - 1, lo)
    }

    /// Whether they run against the declared direction.
    pub fn reversed(self) -> bool {
        self.left < self.right
    }

    /// The same elements in a value of their own, in which they run as they
    /// were declared.
    pub fn alone(self) -> Self {
        Self {
            left: self.left.saturating_sub(self.left.min(self.right)),
            right: self.right.saturating_sub(self.left.min(self.right)),
            field: self.field,
        }
    }

    /// The positions from the first to the last.
    pub fn positions(self) -> impl DoubleEndedIterator<Item = u32> {
        let (low, high) = (self.left.min(self.right), self.left.max(self.right));
        let reversed = self.reversed();
        (low..=high).map(move |at| if reversed { at } else { high - (at - low) })
    }
}

/// The `nominal` lowering gives a scalar layout of the `c_float` lang item, the
/// only name the backend reads to store a C `float`. A user type's nominal is
/// its own module-qualified key, so a user `c_float` never equals it.
pub const C_FLOAT_NOMINAL: &str = "std::ffi::c_float";

/// The representation semantics of one scalar storage leaf. Nominal identity
/// remains on `LayoutKind::Scalar`; this enum describes how engines interpret
/// its bits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScalarDomain {
    /// A plain bit vector with no arithmetic interpretation of its own.
    Bits,
    /// The signed kernel `integer`.
    Integer,
    /// The unsigned kernel `natural`.
    Natural,
    /// A `real`; the slot holds an f64 bit pattern.
    Real,
    /// A `Char`; the slot holds a Unicode code point.
    Character,
    /// An enum, named so consumers can render a discriminant as its variant.
    Enum(String),
}

/// A port direction carried by an applied view.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LayoutDirection {
    /// Driven by the instantiator.
    In,
    /// Driven by the entity.
    Out,
    /// Driven from either side and resolved.
    InOut,
}

/// One field within a [`LayoutKind::Struct`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LayoutField {
    /// The field's name as written in the source type.
    pub name: String,
    /// Direction supplied by an applied view. Ordinary struct fields have no
    /// direction; permissions belong to the connection using the layout.
    pub direction: Option<LayoutDirection>,
    /// The field's own recursive layout.
    pub layout: SourceLayout,
}

/// A frontend-independent, recursively complete layout for one concrete source
/// value. `span` anchors diagnostics; `kind` retains the distinction between a
/// packed vector (one signal) and an ordinary repeated array (one layout per
/// element), which a bit count alone cannot recover.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SourceLayout {
    /// The declaration this layout was derived from.
    pub span: crate::diag::Span,
    /// The shape itself.
    pub kind: LayoutKind,
}

/// The shape of a source value, retained after flattening so consumers can
/// rebuild what the user declared.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LayoutKind {
    /// A single storage leaf.
    Scalar {
        /// Bit width.
        width: u32,
        /// How the bits are interpreted.
        domain: ScalarDomain,
        /// The declared type's name, when it has a nominal identity.
        nominal: Option<String>,
        /// The declaration `nominal` (or an enum `domain`) spells, when it
        /// has one: lowering selects implementations by it, never by name.
        owner: Option<crate::resolve::DefId>,
        /// Dynamic value constraint for ranged numerics, not an index range.
        value_range: Option<(i64, i64)>,
    },
    /// A source array represented by one packed signal.
    Packed {
        /// Total bit width of the packed signal.
        width: u32,
        /// The bits each element takes. More than one only in a plain array,
        /// whose elements are then whole codes of their enum.
        field: u32,
        /// The nominal vector family, such as `unsigned`; empty for a plain
        /// array, `[Bit; 8]`.
        family: String,
        /// The family's declaration, which `family` spells.
        owner: Option<crate::resolve::DefId>,
        /// Whether the value is two's complement (`signed`, by the family's
        /// lang role), so resizing extends its top bit and debuggers and C
        /// read it as a signed integer.
        signed: bool,
        /// The declared index range, when it is known.
        range: Option<LayoutRange>,
        /// The element enum, when elements render as variants.
        element_enum: Option<String>,
        /// The layout of an element that is a vector or a struct, each in a
        /// field as `storage::stored_leaves` lays it out.
        element: Option<Box<SourceLayout>>,
        /// The declaration `element_enum` spells: lowering selects an
        /// element's operators by it, never by name.
        element_owner: Option<crate::resolve::DefId>,
    },
    /// A source array represented recursively (and currently flattened into
    /// one signal per scalar leaf).
    Array {
        /// The declared index range, when it is known.
        range: Option<LayoutRange>,
        /// The element's own layout, applied at every index.
        element: Box<SourceLayout>,
    },
    /// A source struct, flattened into one signal per scalar leaf.
    Struct {
        /// The struct type's name.
        name: String,
        /// Applied directional view, when this value was declared through one.
        view: Option<String>,
        /// The declarations `view` and `name` spell, as an implementation
        /// owner: `(view, Some(struct))` through a view, else `(struct,
        /// None)`. A tuple or an anonymous aggregate has none.
        owner: Option<(crate::resolve::DefId, Option<crate::resolve::DefId>)>,
        /// The fields, in declaration order.
        fields: Vec<LayoutField>,
        /// A payload enum (`syntax::sum`): its first field is the generated
        /// tag (`EnumDecl::sum_tag`), and the variants overlay one region.
        overlay: bool,
    },
    /// A best-effort placeholder for an unresolved/parametric source type.
    /// Keeping it in the tree is more useful to diagnostics and tools than
    /// silently dropping that branch.
    Opaque {
        /// The rendered type name, so diagnostics can still say what it was.
        name: String,
        /// The width, when even that much is known.
        width: Option<u32>,
    },
}

/// Where a ranged number nothing initializes starts, stored in `width` bits:
/// the value of its range nearest zero, when zero is outside it
/// (`integer<2..5>` at 2, `integer<-5..-2>` at -2). `None` when the range
/// holds zero, which is then the start, as for any number. Zero outside the
/// range failed the value's own range check before anything wrote it.
pub fn range_start((left, right): (i64, i64), width: u32) -> Option<u64> {
    let (low, high) = (left.min(right), left.max(right));
    let start = if low > 0 {
        low
    } else if high < 0 {
        high
    } else {
        return None;
    };
    Some(start as u64 & (u64::MAX >> (64 - width.clamp(1, 64))))
}

impl SourceLayout {
    /// An array of `element`s. Values of an enum share one register, each in a
    /// field of it, and so do vectors and structs, each in its stored form
    /// (`storage::stored_leaves`); `holds_codes` says of an enum whether a
    /// vector of it keeps codes beyond its value plane. Without a range it is
    /// a runtime handle or not sized yet.
    pub fn array(
        span: crate::diag::Span,
        range: Option<LayoutRange>,
        element: Self,
        holds_codes: &dyn Fn(&str) -> bool,
    ) -> Self {
        let length = range
            .and_then(LayoutRange::len)
            .and_then(|length| u32::try_from(length).ok());
        let composite = length.and_then(|length| {
            let field = crate::ir::storage::composite_field(&element, holds_codes)?;
            Some((length.checked_mul(field)?, field))
        });
        if let Some((width, field)) = composite {
            let kind = LayoutKind::Packed {
                width,
                field,
                family: String::new(),
                range,
                owner: None,
                signed: false,
                element_enum: None,
                element: Some(Box::new(element)),
                element_owner: None,
            };
            return Self { span, kind };
        }
        let kind = match (&element.kind, length) {
            (
                LayoutKind::Scalar {
                    width: field,
                    domain: ScalarDomain::Enum(name),
                    owner,
                    ..
                },
                Some(length),
            ) if (1..=crate::ir::storage::WIDEST_PACKED_FIELD).contains(field)
                && length.checked_mul(*field).is_some() =>
            {
                LayoutKind::Packed {
                    width: length * field,
                    field: *field,
                    family: String::new(),
                    owner: None,
                    signed: false,
                    range,
                    element_enum: Some(name.clone()),
                    element: None,
                    element_owner: *owner,
                }
            }
            _ => LayoutKind::Array {
                range,
                element: Box::new(element),
            },
        };
        Self { span, kind }
    }

    /// The bits each element of a packed layout takes.
    pub fn field(&self) -> u32 {
        match &self.kind {
            LayoutKind::Packed { field, .. } => *field,
            _ => 1,
        }
    }

    /// How many elements an array has.
    pub fn length(&self) -> Option<u64> {
        match &self.kind {
            LayoutKind::Packed { width, field, .. } => Some(u64::from(width / field)),
            LayoutKind::Array { range, .. } => (*range)?.len(),
            _ => None,
        }
    }

    /// Whether this is a plain array (`[Bit; 8]`) in one signal.
    pub fn is_packed_array(&self) -> bool {
        matches!(&self.kind, LayoutKind::Packed { family, .. } if family.is_empty())
    }

    /// Whether this is a `natural`.
    pub fn is_natural(&self) -> bool {
        matches!(
            self.kind,
            LayoutKind::Scalar {
                domain: ScalarDomain::Natural,
                ..
            }
        )
    }

    /// The element of an array of vectors or structs in one signal, each
    /// element in a field.
    pub fn composite_element(&self) -> Option<&SourceLayout> {
        match &self.kind {
            LayoutKind::Packed {
                element: Some(element),
                ..
            } => Some(element),
            _ => None,
        }
    }

    /// Whether this is, or holds, an array of vectors or structs in one
    /// signal: its bits are as wide as their fields, not as its type.
    pub fn holds_composite(&self) -> bool {
        match &self.kind {
            LayoutKind::Packed { element, .. } => element.is_some(),
            LayoutKind::Array { element, .. } => element.holds_composite(),
            LayoutKind::Struct { fields, .. } => {
                fields.iter().any(|field| field.layout.holds_composite())
            }
            LayoutKind::Scalar { .. } | LayoutKind::Opaque { .. } => false,
        }
    }

    /// The same layout with the elements of every plain packed array apart, as
    /// a table of constants keeps them.
    pub(crate) fn spread(&self) -> Self {
        let kind = match &self.kind {
            LayoutKind::Packed {
                range,
                element: Some(element),
                ..
            } => LayoutKind::Array {
                range: *range,
                element: Box::new(element.spread()),
            },
            LayoutKind::Packed {
                field,
                family,
                range,
                element_enum: Some(name),
                element_owner,
                ..
            } if family.is_empty() => LayoutKind::Array {
                range: *range,
                element: Box::new(Self {
                    span: self.span,
                    kind: LayoutKind::Scalar {
                        width: *field,
                        domain: ScalarDomain::Enum(name.clone()),
                        nominal: Some(name.clone()),
                        owner: *element_owner,
                        value_range: None,
                    },
                }),
            },
            LayoutKind::Array { range, element } => LayoutKind::Array {
                range: *range,
                element: Box::new(element.spread()),
            },
            LayoutKind::Struct {
                name,
                view,
                owner,
                fields,
                overlay,
            } => LayoutKind::Struct {
                name: name.clone(),
                view: view.clone(),
                owner: *owner,
                overlay: *overlay,
                fields: fields
                    .iter()
                    .map(|field| LayoutField {
                        layout: field.layout.spread(),
                        ..field.clone()
                    })
                    .collect(),
            },
            kind => kind.clone(),
        };
        Self {
            span: self.span,
            kind,
        }
    }

    /// Total logical bits in this value, with recursive checked arithmetic.
    /// Unknown widths and an overflow return `None` rather than inventing a
    /// truncated aggregate size.
    pub fn bit_width(&self) -> Option<u64> {
        match &self.kind {
            LayoutKind::Scalar { width, .. } | LayoutKind::Packed { width, .. } => {
                (*width != 0).then_some(u64::from(*width))
            }
            // An element is stored as a field is: `[String; 2]` holds two
            // 64-bit handles (#871).
            LayoutKind::Array { range, element } => (*range)?
                .len()?
                .checked_mul(u64::from(element.field_width()?)),
            LayoutKind::Struct { fields, .. } if self.is_overlay() => {
                let (tag, variants) = fields.split_first()?;
                let payload = variants.iter().try_fold(0u32, |widest, variant| {
                    Some(widest.max(variant.layout.field_width()?))
                })?;
                u64::from(tag.layout.field_width()?).checked_add(u64::from(payload))
            }
            LayoutKind::Struct { fields, .. } => fields.iter().try_fold(0u64, |total, field| {
                total.checked_add(u64::from(field.layout.field_width()?))
            }),
            LayoutKind::Opaque { width, .. } => width.map(u64::from),
        }
    }

    /// A newtype (`struct Vector<T, N>([T; N])`): its one field `0`, which
    /// an `Assign` from the wrapped type fills.
    pub fn newtype_field(&self) -> Option<&SourceLayout> {
        match &self.kind {
            LayoutKind::Struct { fields, .. } => match fields.as_slice() {
                [field] if field.name == "0" => Some(&field.layout),
                _ => None,
            },
            _ => None,
        }
    }

    /// A payload enum (`syntax::sum`): a `tag` of its `__Tag` enum, then one
    /// struct per variant that carries data. Only the tagged variant is ever
    /// read, so the variants share one region after the tag, as wide as the
    /// widest (owner, 2026-12-02).
    pub fn is_overlay(&self) -> bool {
        matches!(self.kind, LayoutKind::Struct { overlay: true, .. })
    }

    /// Whether this is, or holds in signals of their own, a payload enum: its
    /// signals share bits of the value then, so the value is narrower than
    /// they are together.
    pub(crate) fn holds_overlay(&self) -> bool {
        self.is_overlay()
            || match &self.kind {
                LayoutKind::Struct { fields, .. } => {
                    fields.iter().any(|field| field.layout.holds_overlay())
                }
                LayoutKind::Array { element, .. } => element.holds_overlay(),
                _ => false,
            }
    }

    /// Packed width accepted by canonical Process IR values.
    ///
    /// [`Self::bit_width`] deliberately uses `u64` so layout arithmetic stays
    /// wider than the Process-value boundary. Process values and LLVM integer
    /// types use `u32` widths, so this is the single checked conversion at that
    /// boundary. Zero-width and over-wide layouts have no canonical packed
    /// representation.
    pub fn packed_width(&self) -> Option<u32> {
        u32::try_from(self.bit_width()?)
            .ok()
            .filter(|width| *width != 0)
    }

    /// The width this layout takes as a struct field. An unranged array
    /// field is a runtime-owned handle (a `Vec` or `String` field): 64
    /// bits. Anywhere else an unranged array is unconstrained, sized by its
    /// use (`fn f(v: [Logic])`), and has no width of its own.
    // ponytail: a generic `[T; N]` field before `N` is bound reads as a
    // handle too; give handles their own `LayoutKind` if that ever matters.
    pub fn field_width(&self) -> Option<u32> {
        match &self.kind {
            LayoutKind::Array { range: None, .. } => Some(64),
            _ => self.packed_width(),
        }
    }

    /// Number of scalar storage leaves after recursive aggregate flattening.
    pub fn leaf_count(&self) -> Option<u64> {
        match &self.kind {
            LayoutKind::Scalar { .. } | LayoutKind::Packed { .. } => Some(1),
            LayoutKind::Array { range, element } => {
                (*range)?.len()?.checked_mul(element.leaf_count()?)
            }
            LayoutKind::Struct { fields, .. } => fields.iter().try_fold(0u64, |total, field| {
                total.checked_add(field.layout.leaf_count()?)
            }),
            LayoutKind::Opaque { .. } => None,
        }
    }

    /// The declared index range for an indexable layout, or `None` for a
    /// scalar or an unranged one.
    pub fn index_range(&self) -> Option<LayoutRange> {
        match &self.kind {
            LayoutKind::Packed { range, .. } | LayoutKind::Array { range, .. } => *range,
            _ => None,
        }
    }
}
