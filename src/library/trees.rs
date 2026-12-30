//! What a compiled library holds of the syntax: every type of `syntax::ast`, macro
//! tokens, lint directives and source files.

use super::wire::wire;
use crate::diag::lints::{Level, LintDirective};
use crate::diag::SourceFile;
use crate::syntax::ast::*;
use crate::syntax::token::TokenKind;

wire! {
    struct SourceFile { name, text, path }
    struct LintDirective { level, word, names, span, scope }
    enum Level { Allow, Warn, Deny, Forbid }

    struct Module { path, items, lints, span, macro_args => Macros, derived_files, block_uses }
    struct Path { segments, span }
    struct Ident { text, span }
    enum Item {
        Using(using), Const(constant), Fn(function), ExternBlock { abi, fns, span },
        Struct(structure), View(view), Enum(enumeration), Entity(entity),
        Impl(implementation), Trait(contract), AttrDecl(attribute), AttrBinding(binding),
        Macro(definition), MacroCall { path, span },
    }

    struct MacroToken { kind, span, text }
    enum MacroDelim { Paren, Bracket, Brace }
    struct MacroArgs { delim, tokens, parsed }
    struct MacroDecl { is_pub, name, params, body => Macros, span }
    struct MacroParam { name, kind, variadic }
    enum FragmentKind { Expr, Ident, Type, Path, Stmt, Item, Tokens }

    struct Using { is_pub, kind, span }
    enum UsingKind { Import { base, names }, Alias { name, params, ty } }
    struct ImportName { via, name, local, glob, expanded }
    struct ConstDecl { is_pub, name, ty, value, span }
    struct Params { params }
    struct Param { name, bound, span }
    struct StructDecl { is_pub, name, params, base, fields, derives, vector, span }
    struct Field { is_pub, name, ty, span }
    struct ViewDecl { is_pub, name, params, target, fields, span }
    struct ViewField { dir, name, span }
    struct EnumDecl { is_pub, name, params, repr, variants, span, sum_tag }
    struct EnumVariant { name, value, payload, span }
    enum VariantPayload { Tuple(types), Struct(fields) }
    struct EntityDecl { attrs, is_pub, is_extern, name, params, ports, span }
    struct Port { dir, name, ty, attrs, span }
    enum Direction { In, Out, Inout }
    struct TraitDecl { is_pub, name, params, items, types, span }
    struct AttrDecl { is_pub, name, ty, targets, default, span }
    struct AttrBinding { name, object, value, span }
    struct Attr { name, value, span, directive }

    struct ImplDecl { attrs, params, trait_, trait_args, target, associated, items, span }
    enum ImplItem {
        Const(constant), Type { name, ty, span }, Let(local), Fn(function),
        ModeField { dir, name, span }, Process(process), Stmt(statement),
        AttrBinding(binding), Block(block), Attr(attribute),
    }
    struct ImplBlock { label, items, span }
    struct ProcessDecl { label, body => Bodies, span }
    struct FnDecl { is_pub, name, generics, params, ret, body => Bodies, span, inline, track_caller, is_static }
    enum Inline { Auto, Hint, Always, Never }
    struct FnParam { is_self, name, ty, span }
    struct LetDecl { attrs, name, ty, value, span, is_static }

    struct Block { stmts, span }
    enum Stmt {
        Let(local), Use(using), Assign { label, target, value, after, span }, If(chain),
        Match(selection), For { label, var, range, body, span }, While { cond, body, span },
        Expr(expression), Process(process), Return { value, span },
    }
    struct IfStmt { label, cond, then, else_, span }
    enum ElseBranch { Block(block), If(chain) }
    struct MatchStmt { scrutinee, arms, span }
    struct MatchArm { pattern, body, span }
    enum Pattern {
        Variant { path, fields, span }, Wildcard, Path(path), BitPattern { text, span },
        Or { alts, span }, Range { lo, hi, span }, Bounds { lo, hi, span },
        Tuple { elems, span }, CharLit { ch, span },
    }
    enum VariantPatterns { Tuple(patterns), Struct { fields, rest } }

    enum Expr {
        Int { text, span }, SuffixLit { text, suffix, span }, BitStrLit { base, digits, span },
        CharLit { ch, span }, StrLit { text, span }, Path(path), Field { base, field, span },
        SysAttr { base, attr, span }, Index { base, index, span }, Range { lo, hi, span },
        PartialRange { lo, hi, span }, Unary { op, rhs, span }, Binary { op, lhs, rhs, span },
        IfExpr { cond, then, els, span }, Match { scrutinee, arms, span },
        Call { callee, type_args, qualifier, args, bang, span },
        Construct { ty, args, spread, span }, Tuple { elems, span }, Concat { parts, span },
        Array { elems, span }, Repeat { value, count, span },
    }
    struct ConnectArg { field, value, span }
    enum UnOp { Neg, Not, Custom { symbol, precedence } }
    enum BinOp {
        Add, Sub, Mul, Div, Rem, And, Or, Custom { symbol, precedence }, Shl, Shr, Eq, Ne, Lt,
        Le, Gt, Ge,
    }
    enum Type {
        Path(path), Indexed { base, index, vector, span }, Generic { base, args, span },
        Tuple { elems, span }, View { view, target, span },
    }
    enum GenericArg {
        Positional(value), PositionalType(ty), Named { name, value }, NamedType { name, ty },
    }

    enum TokenKind {
        Ident, Int, Float, CharacterLit, StrLit, Module, Using, Use, Type, Super, Pub, Entity,
        Impl, Struct, View, Enum, Trait, Attr, Const, Let, Fn, Macro, Process, In, Out, Inout,
        If, Else, Match, For, While, Static, Return, Extern, SelfKw, LParen, RParen, LBrace,
        RBrace, LBracket, RBracket, Lt, Gt, ColonColon, Colon, Semi, Comma, Dot, DotDot, Eq,
        EqEq, FatArrow, Arrow, Amp, Pipe, Plus, Minus, Star, Slash, Percent, PlusEq, MinusEq,
        StarEq, SlashEq, PercentEq, AmpEq, PipeEq, Shl, Shr, Bang, BangEq, LtEq, GtEq, CustomOp,
        Pound, Dollar, Tick, Comment, Eof, Unknown,
    }
}
