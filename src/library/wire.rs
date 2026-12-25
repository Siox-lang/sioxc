//! Bytes: numbers, text, lists and session numbers, and the [`wire!`] macro that
//! lists a struct or enum once for both directions.
//!
//! A file has several sections ([`Section`]), and each is a stream of its own with
//! its own tables of text and types. The reader takes the same turns as the writer,
//! so no stream needs positions in another.
//!
//! Damaged input: a length is never believed, lists grow as their elements are
//! read, and every element takes at least a byte. Text and types that are written
//! once and named afterwards are short ([`SHARED`]), so that a byte cannot stand
//! for a megabyte.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::hash::Hash;
use std::sync::Arc;

use super::{Damage, LibraryError, Offsets, Outside, OutsideFile, Section};
use crate::diag::{FileId, Span};
use crate::resolve::{DefId, PersistentDefId};
use crate::types::Ty;

/// Trees deeper than this are refused in both directions. A chain of operators
/// takes a level for each, which is why it is far more than anybody nests.
pub(super) const MAX_DEPTH: u32 = 1 << 15;
/// Text and types of more bytes than this are written out each time.
const SHARED: usize = 255;

/// A value with a place in a compiled library.
pub(crate) trait Wire: Sized {
    fn write(&self, w: &mut Writer<'_>);
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage>;
    /// Whether the library declares this, for what has a place in the program.
    fn is_own(&self, _: &Numbers<'_>) -> Option<bool> {
        None
    }
}

/// A type: written in full the first time and by number afterwards.
pub(crate) trait Shared: Sized {
    fn write_whole(&self, w: &mut Writer<'_>);
    fn read_whole(r: &mut Reader<'_>) -> Result<Self, Damage>;
}

/// A key of a table. Tables are written sorted, in the order of the program.
pub(crate) trait Key: Wire + Eq + Hash {
    fn order(&self, other: &Self) -> Ordering;
}

/// A table about the whole program, of which a library holds its own entries.
pub(crate) trait Table: Sized {
    fn write_own(&self, w: &mut Writer<'_>);
    fn read_own(r: &mut Reader<'_>) -> Result<Self, Damage>;
    /// Add a library's entries to a program's.
    fn append(&mut self, other: Self);
}

const NOT_OWN: u32 = u32::MAX;

/// The library's numbers for what it declares, by the session's.
pub(crate) struct Numbers<'a> {
    pub(super) files: Vec<u32>,
    pub(super) definitions: Vec<u32>,
    /// By [`Span::expansion`] less one.
    pub(super) expansions: Vec<u32>,
    /// The session's numbers of the own definitions, in order.
    pub(super) own_definitions: Vec<u32>,
    pub(super) identity: &'a dyn Fn(DefId) -> Option<PersistentDefId>,
    pub(super) outside_file: &'a dyn Fn(FileId) -> Option<OutsideFile>,
    /// The call that a macro expansion was made for.
    pub(super) call: &'a dyn Fn(u32) -> Option<Span>,
}

/// Number the own ones from zero, and list their old numbers.
pub(super) fn renumber(own: impl Iterator<Item = bool>) -> (Vec<u32>, Vec<u32>) {
    let mut chosen = Vec::new();
    let numbers = own
        .enumerate()
        .map(|(old, own)| {
            if !own {
                return NOT_OWN;
            }
            chosen.push(old as u32);
            chosen.len() as u32 - 1
        })
        .collect();
    (numbers, chosen)
}

/// The library's number, for something it declares.
pub(super) fn own_number(numbers: &[u32], session: u32) -> Option<u32> {
    numbers
        .get(session as usize)
        .copied()
        .filter(|own| *own != NOT_OWN)
}

/// One section being written.
struct Out {
    bytes: Vec<u8>,
    texts: HashMap<Box<str>, u32>,
    types: HashMap<Vec<u8>, u32>,
    files: HashMap<FileId, u32>,
    definitions: HashMap<DefId, u32>,
    expansions: HashMap<u32, u32>,
    last: Span,
}

/// No span: the first one of a section always names its file.
const NOWHERE: Span = Span {
    file: FileId(NOT_OWN),
    start: 0,
    end: 0,
    expansion: 0,
};

impl Out {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            texts: HashMap::new(),
            types: HashMap::new(),
            files: HashMap::new(),
            definitions: HashMap::new(),
            expansions: HashMap::new(),
            last: NOWHERE,
        }
    }
}

pub(crate) struct Writer<'a> {
    pub(super) numbers: &'a Numbers<'a>,
    /// The section being written; its place in `others` is empty meanwhile.
    out: Out,
    current: Section,
    others: Vec<Out>,
    in_type: bool,
    depth: u32,
    /// The first thing that cannot be written.
    failure: Option<LibraryError>,
}

impl<'a> Writer<'a> {
    pub(super) fn new(numbers: &'a Numbers<'a>) -> Self {
        Self {
            numbers,
            out: Out::new(),
            current: Section::Declarations,
            others: Section::ALL.iter().map(|_| Out::new()).collect(),
            in_type: false,
            depth: 0,
            failure: None,
        }
    }

    /// The sections, in the order of [`Section::ALL`].
    pub(super) fn finish(mut self) -> Result<Vec<Vec<u8>>, LibraryError> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        self.others[self.current as usize] = self.out;
        Ok(self.others.into_iter().map(|out| out.bytes).collect())
    }

    pub(super) fn fail(&mut self, failure: LibraryError) {
        self.failure.get_or_insert(failure);
    }

    pub(crate) fn within(&mut self, section: Section, write: impl FnOnce(&mut Self)) {
        let outer = self.current;
        // A module as written is whole in its own section.
        if section == outer || outer == Section::Written {
            return write(self);
        }
        self.turn(section);
        write(self);
        self.turn(outer);
    }

    fn turn(&mut self, section: Section) {
        std::mem::swap(&mut self.out, &mut self.others[self.current as usize]);
        self.current = section;
        std::mem::swap(&mut self.out, &mut self.others[section as usize]);
    }

    pub(crate) fn byte(&mut self, byte: u8) {
        self.out.bytes.push(byte);
    }

    fn number(&mut self, mut number: u64) {
        while number >= 0x80 {
            self.byte(number as u8 | 0x80);
            number >>= 7;
        }
        self.byte(number as u8);
    }

    /// Small either way from zero is short.
    fn signed(&mut self, number: i64) {
        self.number(((number << 1) ^ (number >> 63)) as u64);
    }

    fn text(&mut self, text: &str) {
        if let Some(known) = self.out.texts.get(text) {
            return self.number(u64::from(*known) + 1);
        }
        self.byte(0);
        self.number(text.len() as u64);
        self.out.bytes.extend_from_slice(text.as_bytes());
        if text.len() <= SHARED {
            let next = self.out.texts.len() as u32;
            self.out.texts.insert(text.into(), next);
        }
    }

    fn shared<T: Shared>(&mut self, value: &T) {
        if self.in_type {
            return value.write_whole(self);
        }
        let at = self.out.bytes.len();
        self.byte(0);
        self.in_type = true;
        value.write_whole(self);
        self.in_type = false;
        let whole = &self.out.bytes[at + 1..];
        if whole.len() > SHARED {
            return;
        }
        if let Some(known) = self.out.types.get(whole) {
            let known = *known;
            self.out.bytes.truncate(at);
            self.number(u64::from(known) + 1);
        } else {
            let next = self.out.types.len() as u32;
            self.out.types.insert(whole.to_vec(), next);
        }
    }

    fn deeper(&mut self, write: impl FnOnce(&mut Self)) {
        if self.depth >= MAX_DEPTH {
            return self.fail(LibraryError::TooDeep);
        }
        self.depth += 1;
        write(self);
        self.depth -= 1;
    }

    fn file(&mut self, file: FileId) {
        if let Some(own) = own_number(&self.numbers.files, file.0) {
            return self.number(u64::from(own) << 1);
        }
        let next = self.out.files.len() as u32;
        let known = *self.out.files.entry(file).or_insert(next);
        self.number(u64::from(known) << 1 | 1);
        if known == next {
            match (self.numbers.outside_file)(file) {
                Some(outside) => outside.write(self),
                None => self.fail(LibraryError::UnknownFile),
            }
        }
    }

    fn definition(&mut self, id: DefId) {
        if let Some(own) = own_number(&self.numbers.definitions, id.0) {
            return self.number(u64::from(own) << 1);
        }
        let next = self.out.definitions.len() as u32;
        let known = *self.out.definitions.entry(id).or_insert(next);
        self.number(u64::from(known) << 1 | 1);
        if known == next {
            match (self.numbers.identity)(id) {
                Some(identity) => identity.write(self),
                None => self.fail(LibraryError::NoIdentity(id)),
            }
        }
    }

    /// The distance from the last span, which is mostly near; its file and
    /// expansion only when they change.
    fn span(&mut self, span: Span) {
        let last = self.out.last;
        let moved = (last.file, last.expansion) != (span.file, span.expansion);
        let distance = i64::from(span.start) - i64::from(last.start);
        self.signed(distance << 1 | i64::from(moved));
        if moved {
            self.file(span.file);
            self.expansion(span.expansion);
        }
        self.number(u64::from(span.end.wrapping_sub(span.start)));
        self.out.last = span;
    }

    /// None is 0, own ones are odd, and one of another library is named by its call.
    fn expansion(&mut self, made: u32) {
        if made == 0 {
            return self.byte(0);
        }
        if let Some(own) = own_number(&self.numbers.expansions, made - 1) {
            return self.number(u64::from(own) << 1 | 1);
        }
        let next = self.out.expansions.len() as u32;
        let known = *self.out.expansions.entry(made).or_insert(next);
        self.number((u64::from(known) + 1) << 1);
        if known == next {
            match (self.numbers.call)(made) {
                Some(call) => self.deeper(|w| w.span(call)),
                None => self.fail(LibraryError::UnknownExpansion),
            }
        }
    }
}

/// One section being read.
struct In<'a> {
    bytes: &'a [u8],
    texts: Vec<&'a str>,
    types: Vec<Ty>,
    files: Vec<FileId>,
    definitions: Vec<DefId>,
    /// `None` while the call that names it is read.
    expansions: Vec<Option<u32>>,
    last: Span,
}

impl<'a> In<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            texts: Vec::new(),
            types: Vec::new(),
            files: Vec::new(),
            definitions: Vec::new(),
            expansions: Vec::new(),
            last: NOWHERE,
        }
    }
}

pub(crate) struct Reader<'a> {
    input: In<'a>,
    current: Section,
    others: Vec<In<'a>>,
    in_type: bool,
    depth: u32,
    base: Offsets,
    /// How many files, definitions and expansions the library has.
    count: Offsets,
    outside: &'a Outside,
    /// What [`Damage::Outside`] stands for.
    pub(super) missing: Option<LibraryError>,
}

impl<'a> Reader<'a> {
    /// `sections` in the order of [`Section::ALL`].
    pub(super) fn new(sections: &[&'a [u8]], base: Offsets, outside: &'a Outside) -> Self {
        let mut others: Vec<_> = sections.iter().map(|bytes| In::new(bytes)).collect();
        Self {
            input: std::mem::replace(&mut others[Section::Declarations as usize], In::new(&[])),
            current: Section::Declarations,
            others,
            in_type: false,
            depth: 0,
            base,
            count: Offsets::default(),
            outside,
            missing: None,
        }
    }

    /// How much the library declares. Each takes a byte somewhere, so a number
    /// past the whole input is no number of it.
    pub(super) fn counts(&mut self) -> Result<Offsets, Damage> {
        let all = self.input.bytes.len() + self.others.iter().map(|i| i.bytes.len()).sum::<usize>();
        let base = self.base;
        let mut count = |base: u32| {
            let count = self.number()?;
            if count > all as u64 || u64::from(base) + count >= u64::from(NOT_OWN) {
                return Err(Damage::Length);
            }
            Ok(count as u32)
        };
        self.count = Offsets {
            files: count(base.files)?,
            definitions: count(base.definitions)?,
            expansions: count(base.expansions)?,
        };
        Ok(self.count)
    }

    /// Every section must have been read to its end.
    pub(super) fn finish(&self) -> Result<(), Damage> {
        let rest = self.others.iter().any(|input| !input.bytes.is_empty());
        if rest || !self.input.bytes.is_empty() {
            return Err(Damage::Rest);
        }
        Ok(())
    }

    pub(crate) fn within<T>(
        &mut self,
        section: Section,
        read: impl FnOnce(&mut Self) -> Result<T, Damage>,
    ) -> Result<T, Damage> {
        let outer = self.current;
        // A module as written is whole in its own section.
        if section == outer || outer == Section::Written {
            return read(self);
        }
        self.turn(section);
        let value = read(self);
        self.turn(outer);
        value
    }

    fn turn(&mut self, section: Section) {
        std::mem::swap(&mut self.input, &mut self.others[self.current as usize]);
        self.current = section;
        std::mem::swap(&mut self.input, &mut self.others[section as usize]);
    }

    pub(crate) fn byte(&mut self) -> Result<u8, Damage> {
        let (first, rest) = self.input.bytes.split_first().ok_or(Damage::Cut)?;
        self.input.bytes = rest;
        Ok(*first)
    }

    fn bytes(&mut self, length: usize) -> Result<&'a [u8], Damage> {
        let (bytes, rest) = self
            .input
            .bytes
            .split_at_checked(length)
            .ok_or(Damage::Cut)?;
        self.input.bytes = rest;
        Ok(bytes)
    }

    fn number(&mut self) -> Result<u64, Damage> {
        let first = self.byte()?;
        if first < 0x80 {
            return Ok(u64::from(first));
        }
        let mut number = u64::from(first & 0x7f);
        for shift in (7..64).step_by(7) {
            let byte = self.byte()?;
            // Only one bit is left for the tenth byte.
            if shift == 63 && byte > 1 {
                return Err(Damage::Number);
            }
            number |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(number);
            }
        }
        Err(Damage::Number)
    }

    fn signed(&mut self) -> Result<i64, Damage> {
        let number = self.number()?;
        Ok((number >> 1) as i64 ^ -((number & 1) as i64))
    }

    fn small(&mut self) -> Result<u32, Damage> {
        u32::try_from(self.number()?).map_err(|_| Damage::Number)
    }

    fn length(&mut self) -> Result<usize, Damage> {
        let length = self.number()?;
        if length > self.input.bytes.len() as u64 {
            return Err(Damage::Length);
        }
        Ok(length as usize)
    }

    fn list<T>(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Result<T, Damage>,
    ) -> Result<Vec<T>, Damage> {
        let length = self.length()?;
        // A longer list grows as it is read.
        let page = 4096 / std::mem::size_of::<T>().max(1);
        self.deeper(|r| {
            let mut list = Vec::with_capacity(length.min(page));
            for _ in 0..length {
                list.push(read(r)?);
            }
            Ok(list)
        })
    }

    fn text(&mut self) -> Result<&'a str, Damage> {
        let known = self.number()?;
        if known > 0 {
            let text = self.input.texts.get(known as usize - 1);
            return text.copied().ok_or(Damage::Text);
        }
        let length = self.length()?;
        let text = std::str::from_utf8(self.bytes(length)?).map_err(|_| Damage::Text)?;
        if length <= SHARED {
            self.input.texts.push(text);
        }
        Ok(text)
    }

    fn deeper<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, Damage>,
    ) -> Result<T, Damage> {
        if self.depth >= MAX_DEPTH {
            return Err(Damage::Depth);
        }
        self.depth += 1;
        let value = read(self);
        self.depth -= 1;
        value
    }

    /// An own number, or a place in the section's list of outside things.
    fn reference(&mut self) -> Result<(bool, usize), Damage> {
        let number = self.number()?;
        Ok((number & 1 == 0, (number >> 1) as usize))
    }

    fn file(&mut self) -> Result<FileId, Damage> {
        let (own, number) = self.reference()?;
        if own {
            if number >= self.count.files as usize {
                return Err(Damage::File);
            }
            return Ok(FileId(self.base.files + number as u32));
        }
        if let Some(known) = self.input.files.get(number) {
            return Ok(*known);
        }
        if number > self.input.files.len() {
            return Err(Damage::File);
        }
        let outside = OutsideFile::read(self)?;
        let Some(file) = self.outside.files.get(&outside).copied() else {
            self.missing = Some(LibraryError::MissingFile(outside));
            return Err(Damage::Outside);
        };
        self.input.files.push(file);
        Ok(file)
    }

    fn definition(&mut self) -> Result<DefId, Damage> {
        let (own, number) = self.reference()?;
        if own {
            if number >= self.count.definitions as usize {
                return Err(Damage::Definition);
            }
            return Ok(DefId(self.base.definitions + number as u32));
        }
        if let Some(known) = self.input.definitions.get(number) {
            return Ok(*known);
        }
        if number > self.input.definitions.len() {
            return Err(Damage::Definition);
        }
        let identity = PersistentDefId::read(self)?;
        let Some(id) = self.outside.definitions.get(&identity).copied() else {
            self.missing = Some(LibraryError::MissingDefinition(Box::new(identity)));
            return Err(Damage::Outside);
        };
        self.input.definitions.push(id);
        Ok(id)
    }

    fn span(&mut self) -> Result<Span, Damage> {
        let mut span = self.input.last;
        let head = self.signed()?;
        span.start =
            u32::try_from(i64::from(span.start) + (head >> 1)).map_err(|_| Damage::Number)?;
        if head & 1 == 1 {
            span.file = self.file()?;
            span.expansion = self.expansion()?;
        } else if span.file == NOWHERE.file {
            return Err(Damage::File);
        }
        span.end = span.start.wrapping_add(self.small()?);
        self.input.last = span;
        Ok(span)
    }

    fn expansion(&mut self) -> Result<u32, Damage> {
        let number = self.small()?;
        if number == 0 {
            return Ok(0);
        }
        if number & 1 == 1 {
            let own = number >> 1;
            if own >= self.count.expansions {
                return Err(Damage::Expansion);
            }
            return Ok(self.base.expansions + own + 1);
        }
        let number = (number >> 1) as usize - 1;
        if let Some(known) = self.input.expansions.get(number) {
            return known.ok_or(Damage::Expansion);
        }
        if number > self.input.expansions.len() {
            return Err(Damage::Expansion);
        }
        self.input.expansions.push(None);
        let call = self.deeper(Self::span)?;
        let Some(made) = self.outside.expansions.get(&call).copied() else {
            self.missing = Some(LibraryError::MissingExpansion(call));
            return Err(Damage::Outside);
        };
        self.input.expansions[number] = Some(made);
        Ok(made)
    }
}

/// List structs and enums once, a line per type or variant: writing takes the
/// value apart without `..` or `_`, so a new field or variant does not compile
/// until it is listed here.
///
/// `field => Section` writes a part to another section. `shared` makes a type
/// [`Shared`]. `tables` lists a struct of [`Table`]s.
macro_rules! wire {
    () => {};
    (struct $name:ident {
        $($field:ident $(=> $section:ident)?),* $(,)?
    } $($rest:tt)*) => {
        impl $crate::library::wire::Wire for $name {
            fn write(&self, w: &mut $crate::library::wire::Writer<'_>) {
                let Self { $($field),* } = self;
                $(wire!(@write w $field $(=> $section)?);)*
            }
            fn read(
                r: &mut $crate::library::wire::Reader<'_>,
            ) -> Result<Self, $crate::library::Damage> {
                Ok(Self { $($field: wire!(@read r $(=> $section)?)),* })
            }
        }
        wire! { $($rest)* }
    };
    (enum $name:ident { $($variants:tt)* } $($rest:tt)*) => {
        impl $crate::library::wire::Wire for $name {
            fn write(&self, w: &mut $crate::library::wire::Writer<'_>) {
                wire!(@write_enum self w { $($variants)* })
            }
            fn read(
                r: &mut $crate::library::wire::Reader<'_>,
            ) -> Result<Self, $crate::library::Damage> {
                wire!(@read_enum r { $($variants)* })
            }
        }
        wire! { $($rest)* }
    };
    (shared enum $name:ident { $($variants:tt)* } $($rest:tt)*) => {
        impl $crate::library::wire::Shared for $name {
            fn write_whole(&self, w: &mut $crate::library::wire::Writer<'_>) {
                wire!(@write_enum self w { $($variants)* })
            }
            fn read_whole(
                r: &mut $crate::library::wire::Reader<'_>,
            ) -> Result<Self, $crate::library::Damage> {
                wire!(@read_enum r { $($variants)* })
            }
        }
        wire! { $($rest)* }
    };
    (tables $name:ident { $($field:ident),* $(,)? } $($rest:tt)*) => {
        impl $crate::library::wire::Table for $name {
            fn write_own(&self, w: &mut $crate::library::wire::Writer<'_>) {
                let Self { $($field),* } = self;
                $($crate::library::wire::Table::write_own($field, w);)*
            }
            fn read_own(
                r: &mut $crate::library::wire::Reader<'_>,
            ) -> Result<Self, $crate::library::Damage> {
                Ok(Self { $($field: $crate::library::wire::Table::read_own(r)?),* })
            }
            fn append(&mut self, other: Self) {
                let Self { $($field),* } = other;
                $($crate::library::wire::Table::append(&mut self.$field, $field);)*
            }
        }
        wire! { $($rest)* }
    };
    (@write $w:ident $field:ident) => { $crate::library::wire::Wire::write($field, $w) };
    (@write $w:ident $field:ident => $section:ident) => {
        $w.within($crate::library::Section::$section, |w| {
            $crate::library::wire::Wire::write($field, w)
        })
    };
    (@read $r:ident) => { $crate::library::wire::Wire::read($r)? };
    (@read $r:ident => $section:ident) => {
        $r.within($crate::library::Section::$section, $crate::library::wire::Wire::read)?
    };
    (@write_enum $self:ident $w:ident { $(
        $variant:ident $(( $($item:ident),* ))? $({ $($field:ident),* $(,)? })?
    ),* $(,)? }) => {{
        #[repr(u8)]
        #[allow(clippy::enum_variant_names)]
        enum Tag { $($variant),* }
        match $self {
            $(Self::$variant $(( $($item),* ))? $({ $($field),* })? => {
                $w.byte(Tag::$variant as u8);
                $($($crate::library::wire::Wire::write($item, $w);)*)?
                $($($crate::library::wire::Wire::write($field, $w);)*)?
            })*
        }
    }};
    (@read_enum $r:ident { $(
        $variant:ident $(( $($item:ident),* ))? $({ $($field:ident),* $(,)? })?
    ),* $(,)? }) => {{
        #[repr(u8)]
        #[allow(clippy::enum_variant_names)]
        enum Tag { $($variant),* }
        match $r.byte()? {
            $(tag if tag == Tag::$variant as u8 => Ok(Self::$variant
                $(( $({ let $item = $crate::library::wire::Wire::read($r)?; $item }),* ))?
                $({ $($field: $crate::library::wire::Wire::read($r)?),* })?),)*
            _ => Err($crate::library::Damage::Tag),
        }
    }};
}
pub(crate) use wire;

/// Numbers of at most 64 bits, short when small.
macro_rules! numbers {
    ($($number:ident)*) => {$(
        impl Wire for $number {
            fn write(&self, w: &mut Writer<'_>) {
                w.number(*self as u64);
            }
            fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
                Self::try_from(r.number()?).map_err(|_| Damage::Number)
            }
        }
    )*};
}
numbers!(u8 u32 u64 usize);

impl Wire for i64 {
    fn write(&self, w: &mut Writer<'_>) {
        w.signed(*self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.signed()
    }
}

impl Wire for i128 {
    fn write(&self, w: &mut Writer<'_>) {
        match i64::try_from(*self) {
            Ok(small) => {
                w.byte(0);
                w.signed(small);
            }
            Err(_) => {
                w.byte(1);
                w.out.bytes.extend_from_slice(&self.to_le_bytes());
            }
        }
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        if !bool::read(r)? {
            return r.signed().map(Self::from);
        }
        let bytes = r.bytes(16)?.try_into().map_err(|_| Damage::Cut)?;
        Ok(Self::from_le_bytes(bytes))
    }
}

impl Wire for f64 {
    fn write(&self, w: &mut Writer<'_>) {
        w.out.bytes.extend_from_slice(&self.to_le_bytes());
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        let bytes = r.bytes(8)?.try_into().map_err(|_| Damage::Cut)?;
        Ok(Self::from_le_bytes(bytes))
    }
}

impl Wire for bool {
    fn write(&self, w: &mut Writer<'_>) {
        w.byte(u8::from(*self));
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        match r.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Damage::Tag),
        }
    }
}

impl Wire for char {
    fn write(&self, w: &mut Writer<'_>) {
        w.number(u64::from(*self));
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Self::from_u32(r.small()?).ok_or(Damage::Text)
    }
}

impl Wire for String {
    fn write(&self, w: &mut Writer<'_>) {
        w.text(self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.text().map(str::to_owned)
    }
}

impl Wire for std::path::PathBuf {
    fn write(&self, w: &mut Writer<'_>) {
        match self.to_str() {
            Some(text) => w.text(text),
            None => w.fail(LibraryError::PathText(self.clone())),
        }
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.text().map(Self::from)
    }
}

impl Wire for FileId {
    fn write(&self, w: &mut Writer<'_>) {
        w.file(*self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.file()
    }
}

impl Wire for DefId {
    fn write(&self, w: &mut Writer<'_>) {
        w.definition(*self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.definition()
    }
    fn is_own(&self, numbers: &Numbers<'_>) -> Option<bool> {
        Some(own_number(&numbers.definitions, self.0).is_some())
    }
}

impl Wire for Span {
    fn write(&self, w: &mut Writer<'_>) {
        w.span(*self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.span()
    }
    /// Code of the library's files, or made by an expansion written in them.
    fn is_own(&self, numbers: &Numbers<'_>) -> Option<bool> {
        Some(match self.expansion {
            0 => own_number(&numbers.files, self.file.0).is_some(),
            made => own_number(&numbers.expansions, made - 1).is_some(),
        })
    }
}

impl Wire for Ty {
    fn write(&self, w: &mut Writer<'_>) {
        w.shared(self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        if r.in_type {
            return Self::read_whole(r);
        }
        let known = r.number()?;
        if known > 0 {
            let ty = r.input.types.get(known as usize - 1);
            return ty.cloned().ok_or(Damage::Type);
        }
        let before = r.input.bytes.len();
        r.in_type = true;
        let ty = Self::read_whole(r);
        r.in_type = false;
        let ty = ty?;
        if before - r.input.bytes.len() <= SHARED {
            r.input.types.push(ty.clone());
        }
        Ok(ty)
    }
}

impl Wire for () {
    fn write(&self, _: &mut Writer<'_>) {}
    fn read(_: &mut Reader<'_>) -> Result<Self, Damage> {
        Ok(())
    }
}

impl<T: Wire> Wire for Option<T> {
    fn write(&self, w: &mut Writer<'_>) {
        self.is_some().write(w);
        if let Some(value) = self {
            value.write(w);
        }
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        bool::read(r)?.then(|| T::read(r)).transpose()
    }
}

impl<T: Table> Table for Box<T> {
    fn write_own(&self, w: &mut Writer<'_>) {
        T::write_own(self, w);
    }
    fn read_own(r: &mut Reader<'_>) -> Result<Self, Damage> {
        T::read_own(r).map(Box::new)
    }
    fn append(&mut self, other: Self) {
        T::append(self, *other);
    }
}

impl<T: Wire> Wire for Box<T> {
    fn write(&self, w: &mut Writer<'_>) {
        w.deeper(|w| T::write(self, w));
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.deeper(T::read).map(Box::new)
    }
}

impl<T: Wire> Wire for Arc<T> {
    fn write(&self, w: &mut Writer<'_>) {
        w.deeper(|w| T::write(self, w));
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.deeper(T::read).map(Arc::new)
    }
}

fn write_list<T: Wire>(list: &[T], w: &mut Writer<'_>) {
    list.len().write(w);
    w.deeper(|w| list.iter().for_each(|value| value.write(w)));
}

impl<T: Wire> Wire for Vec<T> {
    fn write(&self, w: &mut Writer<'_>) {
        write_list(self, w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.list(T::read)
    }
}

impl<T: Wire> Wire for Arc<[T]> {
    fn write(&self, w: &mut Writer<'_>) {
        write_list(self, w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        r.list(T::read).map(Into::into)
    }
}

/// A pair is where its first half is.
impl<A: Wire, B: Wire> Wire for (A, B) {
    fn write(&self, w: &mut Writer<'_>) {
        self.0.write(w);
        self.1.write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Ok((A::read(r)?, B::read(r)?))
    }
    fn is_own(&self, numbers: &Numbers<'_>) -> Option<bool> {
        self.0.is_own(numbers)
    }
}

impl Key for Span {
    fn order(&self, other: &Self) -> Ordering {
        let key = |span: &Self| (span.file.0, span.expansion, span.start, span.end);
        key(self).cmp(&key(other))
    }
}

impl Key for DefId {
    fn order(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl Key for String {
    fn order(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl Key for usize {
    fn order(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl<A: Key, B: Key> Key for (A, B) {
    fn order(&self, other: &Self) -> Ordering {
        self.0.order(&other.0).then_with(|| self.1.order(&other.1))
    }
}

type Entries<'a, K, V> = Vec<(&'a K, &'a V)>;

fn write_entries<K: Key, V: Wire>(mut entries: Entries<'_, K, V>, w: &mut Writer<'_>) {
    entries.sort_unstable_by(|a, b| a.0.order(b.0));
    entries.len().write(w);
    for (key, value) in entries {
        key.write(w);
        value.write(w);
    }
}

fn read_entries<K: Key, V: Wire, S: BuildHasher>(
    map: &mut HashMap<K, V, S>,
    r: &mut Reader<'_>,
) -> Result<(), Damage> {
    let length = r.length()?;
    // A key and a value take two bytes at least, and tables do not nest.
    map.reserve(length.min(r.input.bytes.len() / 2));
    r.deeper(|r| {
        for _ in 0..length {
            let key = K::read(r)?;
            if map.insert(key, V::read(r)?).is_some() {
                return Err(Damage::Twice);
            }
        }
        Ok(())
    })
}

/// A whole map, inside something else.
impl<K: Key, V: Wire, S: BuildHasher + Default> Wire for HashMap<K, V, S> {
    fn write(&self, w: &mut Writer<'_>) {
        write_entries(self.iter().collect(), w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, Damage> {
        let mut map = Self::default();
        read_entries(&mut map, r)?;
        Ok(map)
    }
}

/// An entry is the library's if its key is, or its value where the key is a mere
/// name (a lang role).
impl<K: Key, V: Wire, S: BuildHasher + Default> Table for HashMap<K, V, S> {
    fn write_own(&self, w: &mut Writer<'_>) {
        let numbers = w.numbers;
        let own = self.iter().filter(|(key, value)| {
            key.is_own(numbers)
                .or_else(|| value.is_own(numbers))
                .unwrap_or(true)
        });
        write_entries(own.collect(), w);
    }
    fn read_own(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Wire::read(r)
    }
    fn append(&mut self, other: Self) {
        self.extend(other);
    }
}

/// No value at all: a set is a map without them.
struct Nothing;

impl Wire for Nothing {
    fn write(&self, _: &mut Writer<'_>) {}
    fn read(_: &mut Reader<'_>) -> Result<Self, Damage> {
        Ok(Self)
    }
}

impl<K: Key + Clone> Table for HashSet<K> {
    fn write_own(&self, w: &mut Writer<'_>) {
        let map: HashMap<K, Nothing> = self.iter().map(|key| (key.clone(), Nothing)).collect();
        map.write_own(w);
    }
    fn read_own(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Ok(HashMap::<K, Nothing>::read_own(r)?.into_keys().collect())
    }
    fn append(&mut self, other: Self) {
        self.extend(other);
    }
}

impl<T: Table + Clone> Table for Arc<T> {
    fn write_own(&self, w: &mut Writer<'_>) {
        T::write_own(self, w);
    }
    fn read_own(r: &mut Reader<'_>) -> Result<Self, Damage> {
        T::read_own(r).map(Arc::new)
    }
    fn append(&mut self, other: Self) {
        Arc::make_mut(self).append(Arc::unwrap_or_clone(other));
    }
}

/// A table with a value for each definition, or for the first ones.
impl<T: Wire> Table for Vec<T> {
    fn write_own(&self, w: &mut Writer<'_>) {
        let own = &w.numbers.own_definitions;
        let own: Vec<_> = own.iter().filter_map(|id| self.get(*id as usize)).collect();
        own.len().write(w);
        own.into_iter().for_each(|value| value.write(w));
    }
    fn read_own(r: &mut Reader<'_>) -> Result<Self, Damage> {
        Wire::read(r)
    }
    fn append(&mut self, other: Self) {
        self.extend(other);
    }
}
