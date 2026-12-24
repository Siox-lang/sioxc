//! Aggregate, metavalue, numeric, local-storage, and layout tests.

use super::*;

#[test]
fn constant_storage_queries_use_each_declared_layout() {
    let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
    let values = [
        ProcessValue {
            span,
            ty: None,
            bit_width: None,
            kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![u64::MAX])),
        },
        ProcessValue {
            span,
            ty: None,
            bit_width: None,
            kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![1])),
        },
        ProcessValue {
            span,
            ty: None,
            bit_width: None,
            kind: ProcessValueKind::Binary {
                operation: ProcessBinaryOp::Add,
                left: ProcessValueId(0),
                right: ProcessValueId(1),
            },
        },
        ProcessValue {
            span,
            ty: None,
            bit_width: None,
            kind: ProcessValueKind::RawResize {
                operand: ProcessValueId(2),
            },
        },
    ];
    for (domain, expected) in [(ScalarDomain::Bits, Some(0)), (ScalarDomain::Natural, None)] {
        let layouts = [
            None,
            None,
            None,
            Some(SourceLayout {
                span,
                kind: LayoutKind::Scalar {
                    width: 64,
                    domain,
                    nominal: None,
                    owner: None,
                    value_range: None,
                },
            }),
        ];
        assert_eq!(
            arena_constant_integer_with_layouts(ProcessValueId(3), &values, &layouts),
            expected
        );
    }
    let values = [
        values[0].clone(),
        ProcessValue {
            span,
            ty: None,
            bit_width: None,
            kind: ProcessValueKind::RawResize {
                operand: ProcessValueId(0),
            },
        },
    ];
    for width in [1, 3, 8, 64, 81, 128, 257] {
        let layouts = [
            None,
            Some(SourceLayout {
                span,
                kind: LayoutKind::Packed {
                    width,
                    field: 1,
                    family: "UserWord".to_string(),
                    owner: None,
                    signed: false,
                    range: None,
                    element_enum: None,
                    element: None,
                    element_owner: None,
                },
            }),
        ];
        let expected = if width < 64 {
            (1u64 << width) - 1
        } else {
            u64::MAX
        };
        assert_eq!(
            arena_constant_integer_with_layouts(ProcessValueId(1), &values, &layouts),
            Some(i128::from(expected)),
            "width={width}"
        );
    }
    let mut values = values;
    values[1].ty = Some(crate::types::Ty::Integer);
    assert_eq!(arena_constant_integer(ProcessValueId(1), &values), Some(-1));
    let layouts = [
        None,
        Some(SourceLayout {
            span,
            kind: LayoutKind::Scalar {
                width: 64,
                domain: ScalarDomain::Integer,
                nominal: None,
                owner: None,
                value_range: Some((0, 7)),
            },
        }),
    ];
    assert_eq!(
        arena_constant_integer_with_layouts(ProcessValueId(1), &values, &layouts),
        None,
        "a ranged numeric cannot silently narrow an out-of-range value"
    );
}

#[test]
fn narrow_constant_queries_never_wrap_wide_words_into_small_values() {
    let span = crate::diag::Span::new(crate::diag::FileId(0), 0..1);
    let mut padded = vec![0; 128];
    padded[0] = 17;
    for (words, expected) in [
        (vec![1, 0, 1], None),
        (vec![0, u64::MAX], None),
        (vec![0, 0, 0, 1], None),
        (vec![0, 1u64 << 63], None),
        (vec![u64::MAX, i64::MAX as u64], Some(i128::MAX)),
        (padded, Some(17)),
    ] {
        let value = ProcessValue {
            span,
            ty: None,
            bit_width: None,
            kind: ProcessValueKind::Number(ProcessNumber::Integer(words)),
        };
        assert_eq!(
            arena_constant_integer(ProcessValueId(0), &[value]),
            expected
        );
    }
}

#[test]
fn kernel_number_queries_keep_sign_without_reinterpreting_raw_words() {
    for integer in [-2i64, i64::MIN, i64::MAX] {
        for typed in [false, true] {
            let value = ProcessValue {
                span: crate::diag::Span::new(crate::diag::FileId(0), 0..1),
                ty: typed.then_some(crate::types::Ty::Integer),
                bit_width: crate::types::Ty::Integer.bit_width(),
                kind: ProcessValueKind::Number(ProcessNumber::Integer(vec![integer as u64])),
            };
            let expected = if typed {
                i128::from(integer)
            } else {
                i128::from(integer as u64)
            };
            assert_eq!(
                arena_constant_integer(ProcessValueId(0), &[value]),
                Some(expected)
            );
        }
    }
}

/// `{ ..base, .z = 7 }` copied one value per *top-level* field, so a field
/// holding a struct read as a scalar (Unknown) and every leaf under it was
/// silently dropped — the spread carried over nothing nested.
/// A match naming every variant needs no `_`, but the Select chain still
/// bottomed out in `Unknown` — so the exhaustive spelling, the one the
/// non-exhaustive lint asks for, produced a design no engine would run.
#[test]
fn exhaustive_match_expression_needs_no_wildcard() {
    let d = lower_src(
        "module m;\n\
             enum Base { A, B, C }\n\
             entity E { sel: Base in, y: unsigned<8> out }\n\
             impl E { y = match sel { Base::A => 1, Base::B => 2, Base::C => 3 }; }\n\
             entity H {}\n\
             impl H { let sel: Base; let y: unsigned<8>; let e: E = { .sel = sel, .y = y }; }",
    );
    // One arm per variant and none besides: nothing stands in for a value
    // the match cannot take.
    let ProcessValueKind::Match { arms, .. } = written_kind(&d, "H.e.y") else {
        panic!("{:?}", written_kind(&d, "H.e.y"));
    };
    let numbers: Vec<_> = (arms.iter())
        .map(|arm| crate::ir::arena_constant_integer(arm.value, &d.process_ir.values))
        .collect();
    assert_eq!(numbers, [Some(1), Some(2), Some(3)], "{arms:?}");
    assert!(d.validate().is_empty(), "{:?}", d.validate());
}

#[test]
/// An inlined parameter keeps its argument's width rather than the
/// parameter's declared one.
fn an_inlined_parameter_keeps_its_argument_width() {
    let d = lower_src(
        "module m;\n\
             fn width_of(v: integer) -> integer { return v::length; }\n\
             entity E { s: signed<8> in, y: unsigned<8> out }\n\
             impl E { y = width_of(s); }\n\
             entity H {}\n\
             impl H { let s: signed<8>; let y: unsigned<8>; let e: E = { .s = s, .y = y }; }",
    );
    let y = written_to(&d, "H.e.y");
    assert!(
        matches!(y, Some(Expr::Const(8))),
        "the parameter should report the argument's width, got {y:?}"
    );
}

#[test]
/// A positional generic argument binds a value parameter.
fn positional_generic_argument_binds_a_value_parameter() {
    let src = |arg: &str| {
        format!(
            "module m;\n\
                 entity Inc<W: integer> {{ a: unsigned<W> in, y: unsigned<W> out, }}\n\
                 impl<W: integer> Inc<W> {{ y = a + 1; }}\n\
                 entity H {{}}\n\
                 impl H {{ let a: unsigned<4>; let y: unsigned<4>; \
                 let i: Inc<{arg}> = {{ .a = a, .y = y }}; }}"
        )
    };
    for arg in ["W = 4", "4"] {
        let d = lower_src(&src(arg));
        let w = d
            .signals
            .iter()
            .find(|s| s.path.ends_with("i.a"))
            .map(|s| s.width);
        assert_eq!(w, Some(4), "`Inc<{arg}>` should bind W");
    }
}

#[test]
/// A struct spread copies nested leaves, not just top-level fields.
fn spread_copies_nested_leaves() {
    let d = lower_src(
        "module m;\n\
             struct A { x: Bit, y: unsigned<4> }\n\
             struct B { a: A, z: unsigned<4> }\n\
             entity E { oy: unsigned<4> out }\n\
             impl E {\n\
               let base: B;\n\
               base = B { .a = A { .x = '1', .y = 9 }, .z = 2 };\n\
               let upd: B;\n\
               upd = B { ..base, .z = 7 };\n\
               oy = upd.a.y;\n\
             }\n\
             entity H {}\n\
             impl H { let oy: unsigned<4>; let e: E = { .oy = oy }; }",
    );
    let driven = |suffix: &str| {
        d.signals
            .iter()
            .position(|s| s.path.ends_with(suffix))
            .is_some_and(|i| writes(&d, SignalId(i as u32)))
    };
    assert!(driven(".upd.a.y"), "the spread must carry nested leaves");
    assert!(driven(".upd.a.x"), "every leaf, not just the read one");
    assert!(driven(".upd.z"), "and the explicit override");
}

#[test]
/// A composed struct flattens its nested fields.
fn composed_struct_flattens_nested_fields() {
    // Composition replaced extension (§3.28): a struct field holding
    // another struct flattens to dotted leaf signals.
    let d = lower_src(
        "module m;\n\
             struct Header { valid: Bit, kind: unsigned<4> }\n\
             struct Packet { header: Header, data: unsigned<8> }\n\
             entity E { p: Packet out }\n\
             impl E {}\n\
             entity H {}\n\
             impl H { let p: Packet; let dut: E = { .p = p }; }\n",
    );
    let width = |path: &str| d.signals.iter().find(|x| x.path == path).map(|x| x.width);
    assert_eq!(width("H.dut.p.header.valid"), Some(1), "nested field");
    assert_eq!(width("H.dut.p.header.kind"), Some(4), "nested field");
    assert_eq!(width("H.dut.p.data"), Some(8), "own field");
}

#[test]
/// A derivation that adds no variants is representation-identical to its
/// base.
fn same_variant_enum_derivation_is_representation_identical() {
    // A bodyless derivation keeps the base's width and discriminants.
    let d = lower_src(
        "module m;\n\
             enum Base { A, B, C }\n\
             enum Alias(Base);\n\
             entity E { x: Alias out }\n\
             impl E { x = Alias::B; }\n\
             entity H {}\n\
             impl H { let x: Alias; let dut: E = { .x = x }; }\n",
    );
    let sig = d.signals.iter().find(|s| s.path == "H.dut.x").unwrap();
    assert_eq!(sig.width, 2, "3 variants -> 2 bits, same as base");
}

#[test]
/// A bit-string initializer sets the signal's init pattern.
fn bit_string_initializer_sets_init() {
    // `let v: unsigned<4> = "1010"` seeds the signal init to 10 (was 0 — no
    // string-init arm in const_init_value).
    let d = lower_src(
        "module m; entity E { y: unsigned<4> out, }\n\
             impl E { let v: unsigned<4> = \"1010\"; y = v; }\n\
             entity T {}\n\
             impl T { let y: unsigned<4>; let dut: E = { .y = y }; }",
    );
    let v = d
        .signals
        .iter()
        .find(|s| s.path.ends_with(".v"))
        .expect("no .v");
    assert_eq!(v.init, vec![10], "b\"1010\" -> init 10");
}

#[test]
/// A bit string containing a metavalue creates the companion plane.
fn metavalue_bit_string_creates_companion() {
    // A metavalue init spawns a `$meta` companion recording the X element;
    // a plain 2-value init does not.
    let d = lower_src(
            "module m; entity E { y: unsigned<4> out, z: unsigned<4> out, }\n\
             impl E { let v: unsigned<4> = \"1X10\"; let w: unsigned<4> = \"1010\"; y = v; z = w; }\n\
             entity T {}\n\
             impl T { let y: unsigned<4>; let z: unsigned<4>; let dut: E = { .y = y, .z = z }; }",
        );
    let v = d
        .signals
        .iter()
        .position(|s| s.path.ends_with(".v"))
        .expect("v") as u32;
    let w = d
        .signals
        .iter()
        .position(|s| s.path.ends_with(".w"))
        .expect("w") as u32;
    let cid = *d.meta_of.get(&v).expect("v has a metavalue companion");
    // "1X10", the lowest element first: what its value plane does not say.
    let code = |symbol| code_of(&d, "Logic", symbol);
    let codes = ["'0'", "'1'", "'X'", "'1'"].map(code);
    let binary = ["'0'", "'1'"].map(code);
    assert_eq!(
        d.signals[cid as usize].init,
        crate::ir::storage::companion_words(&codes, &binary),
    );
    let width = crate::ir::storage::companion_width(4);
    assert_eq!(Some(d.signals[cid as usize].width), width);
    assert!(d.signals[cid as usize].path.ends_with(".v$meta"));
    assert!(!d.meta_of.contains_key(&w), "clean init gets no companion");
}

#[test]
/// A resolved metavalue companion is terminal: companions never gain
/// companions of their own, which is what bounded the `$meta$meta` chain.
fn resolved_metavalue_companion_is_terminal() {
    // Element-wise resolution builds the discriminant plane from both the
    // value and metavalue planes.  That expression must not make the
    // propagation fixed point infer a companion for the companion itself.
    let d = lower_src(
        "module m;\n\
             impl<T: Resolve> Resolve for [T] {\n\
                 fn resolve(rhs: [T]) -> [T] { return self; }\n\
             }\n\
             impl Resolve for Logic {\n\
                 fn resolve(rhs: Logic) -> Logic {\n\
                     if self == 'Z' { return rhs; }\n\
                     return self;\n\
                 }\n\
             }\n\
             entity Driver { y: unsigned<2> out }\n\
             impl Driver { y = \"X0\"; }\n\
             impl Driver { y = \"01\"; }\n\
             entity T {}\n\
             impl T { let y: unsigned<2>; let d: Driver = { .y = y }; }",
    );

    assert!(
        d.signals
            .iter()
            .any(|signal| signal.path.ends_with("$meta")),
        "the resolved vector still needs one discriminant plane"
    );
    assert!(
        d.signals
            .iter()
            .all(|signal| !signal.path.contains("$meta$meta")),
        "a discriminant plane must never acquire its own companion"
    );
    assert!(
        d.meta_of
            .values()
            .all(|companion| !d.meta_of.contains_key(companion)),
        "the companion relation must have depth one"
    );
}

#[test]
/// Wide metavalue initializers have no element ceiling.
fn wide_metavalue_initializers_have_no_element_limit() {
    let d = lower_src(
        "module m;\n\
             entity T {}\n\
             impl T { let v: unsigned<17> = \"X0000000000000000\"; }\n",
    );
    let v = d
        .signals
        .iter()
        .position(|s| s.path.ends_with(".v"))
        .expect("v signal");
    let cid = *d.meta_of.get(&(v as u32)).expect("wide companion");
    let mut codes = vec![code_of(&d, "Logic", "'0'"); 17];
    codes[16] = code_of(&d, "Logic", "'X'");
    let expected = crate::ir::storage::companion_words(&codes, &codes[..1]);
    let width = crate::ir::storage::companion_width(17);
    assert_eq!(Some(d.signals[cid as usize].width), width);
    assert_eq!(
        d.signals[cid as usize].init, expected,
        "the top element's code crosses the first ABI word"
    );
}

/// Constant evaluation must never let host integer overflow abort the
/// compiler. An `integer` is a 64-bit mathematical number whose overflow is
/// an error (only `unsigned`/`signed` wrap): `1 << 64` is reported at the
/// constant, not folded.
#[test]
fn overflowing_narrow_constant_evaluation_does_not_panic() {
    let diags = lower_diags(
        "module m;\n\
             const FAR: integer = 1 << 64;\n\
             entity E { y: unsigned<128> out, }\n\
             impl E { y = FAR; }\n",
    );
    assert!(
        diags
            .iter()
            .any(|d| d.contains("E-P021") && d.contains("`FAR` overflows its type `integer`")),
        "{diags:?}"
    );
}

#[test]
/// Kernel-`integer` operations retain signed semantics through lowering.
fn kernel_integer_operations_retain_signed_semantics() {
    let design = lower_src(
        "module m;\n\
             entity E {\n\
                 a: integer<-16..15> in,\n\
                 b: integer<-16..15> in,\n\
                 lt: Bit out,\n\
                 q: integer<-16..15> out,\n\
                 shr: integer<-16..15> out,\n\
             }\n\
             impl E {\n\
                 lt = if a < b { '1' } else { '0' };\n\
                 q = a / b;\n\
                 shr = a >> 1;\n\
             }\n",
    );
    let driver = |suffix: &str| written_to(&design, suffix).expect("target driver");
    assert!(matches!(
        driver(".lt"),
        Expr::Select { cond, .. }
            if matches!(cond.as_ref(), Expr::Binary { op: BinOp::SLt, .. })
    ));
    assert!(matches!(
        driver(".q"),
        Expr::Binary {
            op: BinOp::SDiv,
            ..
        }
    ));
    assert!(matches!(
        driver(".shr"),
        Expr::Binary {
            op: BinOp::AShr,
            ..
        }
    ));
}

#[test]
/// A real-to-integer conversion is signed in direct comparisons.
fn real_to_integer_conversion_is_signed_in_direct_comparisons() {
    let design = lower_src(
        "module m;\n\
             entity E {\n\
                 r: real in,\n\
                 lt: Bit out,\n\
             }\n\
             impl E {\n\
                 lt = if integer(r) < 0 { '1' } else { '0' };\n\
             }\n",
    );
    let expr = written_to(&design, ".lt").expect("lt driver");
    assert!(matches!(
        &expr,
        Expr::Select { cond, .. }
            if matches!(
                cond.as_ref(),
                Expr::Binary {
                    op: BinOp::SLt,
                    lhs,
                    ..
                } if matches!(lhs.as_ref(), Expr::Unary { op: UnOp::RealToInt, .. })
            )
    ));
}

#[test]
/// Assigning to a ranged integer may change the storage width.
fn ranged_integer_assignment_can_change_storage_width() {
    let src = "module m;\n\
             entity E {\n\
                 narrow: integer<-16..15> in,\n\
                 wide: integer<-128..127> out,\n\
             }\n\
             impl E { wide = narrow; }\n";
    let diagnostics = lower_diags(src);
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("width mismatch")),
        "{diagnostics:?}"
    );
    let design = lower_src(src);
    let wide = design
        .signals
        .iter()
        .position(|signal| signal.path.ends_with(".wide"))
        .expect("wide integer signal");
    assert!(matches!(
        written(&design, SignalId(wide as u32)),
        Some(Expr::Current(_))
    ));
}

#[test]
/// A chain of aliases retains the terminal signal representation.
fn chained_aliases_retain_terminal_signal_representation() {
    let design = lower_src(
        "module m;\n\
             type Small = integer<-16..15>;\n\
             type Alias = Small;\n\
             type Chars = [Char];\n\
             type Text = Chars;\n\
             entity E { x: Alias in, y: Alias out, }\n\
             impl E { let text: Text = \"abc\"; y = x; }\n",
    );
    for suffix in [".x", ".y"] {
        let signal = design
            .signals
            .iter()
            .find(|signal| signal.path.ends_with(suffix))
            .expect("aliased signal");
        assert_eq!(signal.width, 5);
        assert!(signal.integer);
        assert_eq!(signal.range, Some((-16, 15)));
    }
    let text: Vec<_> = design
        .signals
        .iter()
        .filter(|signal| signal.path.contains(".text["))
        .collect();
    assert_eq!(text.len(), 3);
    assert!(text.iter().all(|signal| signal.char));
}

#[test]
/// Foreign integer calls retain their signed ABI types.
fn foreign_integer_calls_retain_signed_abi_types() {
    let design = lower_src(
        "module m;\n\
             type CWord = integer;\n\
             type CInteger = CWord;\n\
             extern \"C\" { pub fn labs(v: CInteger) -> CInteger; }\n\
             entity E {\n\
                 x: integer<-128..127> in,\n\
                 y: integer<-128..127> out,\n\
             }\n\
             impl E { y = labs(x); }\n",
    );
    let reached = reachable_values(&design);
    let calls: Vec<_> = (design.process_ir.values.iter().enumerate())
        .filter(|(id, _)| reached.contains(&ProcessValueId(*id as u32)))
        .filter_map(|(_, value)| match &value.kind {
            ProcessValueKind::ForeignCall {
                name,
                integer_arguments,
                integer_result,
                ..
            } => Some((name.as_str(), integer_arguments.clone(), *integer_result)),
            _ => None,
        })
        .collect();
    assert_eq!(calls, [("labs", vec![true], true)]);
}

#[test]
fn canonical_foreign_calls_keep_callee_and_argument_anchors() {
    let source = "module m; extern \"C\" { pub fn labs(v: integer) -> integer; }\n\
                  entity E { x: integer in, y: integer out }\n\
                  impl E { y = labs(x); }";
    let design = lower_src(source);
    let call = design.process_ir.values.iter().find(|value| {
        matches!(&value.kind, ProcessValueKind::ForeignCall { name, .. } if name == "labs")
    }).expect("canonical foreign call");
    let callee = source.rfind("labs(x)").unwrap() as u32;
    assert_eq!(
        call.span,
        crate::diag::Span::new(FileId(0), callee..callee + 7)
    );
    let ProcessValueKind::ForeignCall {
        arguments,
        integer_arguments,
        ..
    } = &call.kind
    else {
        unreachable!()
    };
    assert_eq!(integer_arguments, &[true]);
    let argument = &design.process_ir.values[arguments[0].0 as usize];
    assert_eq!(
        argument.span,
        crate::diag::Span::new(FileId(0), callee + 5..callee + 6)
    );
    assert!(matches!(
        argument.kind,
        ProcessValueKind::Signal {
            state: ProcessSignalState::Current,
            ..
        }
    ));
}

#[test]
fn real_promotion_keeps_canonical_integer_calls_and_evaluation_boundaries() {
    let design = lower_src(
        "module m; extern \"C\" { pub fn labs(v: integer) -> integer; }\n\
         entity E { x: integer in, r: real in, a: real out, b: real out, c: real out }\n\
         impl E { a = labs(x) + 0.5; b = integer(r) + 0.5; c = (x >> 1) + 0.5; }",
    );
    assert!(design.validate().is_empty());
    let values = &design.process_ir.values;
    let reached = reachable_values(&design);
    assert_eq!(
        (values.iter().enumerate())
            .filter(|(id, value)| {
                reached.contains(&ProcessValueId(*id as u32))
                    && matches!(value.kind, ProcessValueKind::ForeignCall { .. })
            })
            .count(),
        1,
        "one call of `labs`"
    );
    let promoted: Vec<_> = values
        .iter()
        .filter_map(|value| match value.kind {
            ProcessValueKind::Unary {
                operation: ProcessUnaryOp::IntegerToReal,
                operand,
            } => Some(&values[operand.0 as usize].kind),
            _ => None,
        })
        .collect();
    assert!(promoted
        .iter()
        .any(|kind| matches!(kind, ProcessValueKind::ForeignCall { .. })));
    assert!(promoted.iter().any(|kind| matches!(
        kind,
        ProcessValueKind::Unary {
            operation: ProcessUnaryOp::RealToInteger,
            ..
        }
    )));
    assert!(promoted.iter().any(|kind| matches!(
        kind,
        ProcessValueKind::Binary {
            operation: ProcessBinaryOp::ArithmeticShr,
            ..
        }
    )));
}

#[test]
/// A module constant is its value wherever the hardware reads it.
fn module_constant_expressions_fold_where_read() {
    let source = "module m; const N: integer = 2 + 3;\n\
                  entity E { a: integer out, b: integer out }\n\
                  impl E { a = N; b = N; }";
    let design = lower_src(source);
    assert!(matches!(written_to(&design, "E.a"), Some(Expr::Const(5))));
    assert!(matches!(written_to(&design, "E.b"), Some(Expr::Const(5))));
    assert!(design
        .process_ir
        .validate(design.signals.len() as u32)
        .is_empty());
}

#[test]
/// A hardware block local does not leak out of its block.
fn a_hardware_block_local_does_not_leak_out_of_its_block() {
    let diagnostics = lower_diags(
        "module m;\n\
             entity E { select: Bit in, y: unsigned<8> out }\n\
             impl E {\n\
                 if select == '1' { let temporary: unsigned<8> = 3; y = temporary; }\n\
                 y = temporary;\n\
             }\n",
    );
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.contains("E-P001")
            && diagnostic.contains("unknown value `temporary`")));
    assert!(diagnostics
        .iter()
        .all(|diagnostic| !diagnostic.contains("not lowered to hardware")));
}

#[test]
/// Hardware block locals allocate no signals and leave no `Unknown` in the
/// IR.
fn hardware_block_locals_do_not_allocate_signals_or_leave_unknown_ir() {
    let design = lower_src(
        "module m;\n\
             entity E { select: Bit in, a: unsigned<8> in, y: unsigned<8> out }\n\
             impl E {\n\
                 if select == '1' {\n\
                     let temporary: unsigned<8> = a;\n\
                     temporary = temporary + 1;\n\
                     y = temporary;\n\
                 } else { y = 0; }\n\
             }\n",
    );
    assert!(design
        .signals
        .iter()
        .all(|signal| !signal.path.ends_with(".temporary")));
    assert!(!design.to_ir_string().contains("Unknown"));
}

#[test]
/// Nested runtime access on a block local stays storage-free.
fn nested_runtime_access_on_a_block_local_stays_storage_free() {
    let source = "module m;\n\
             entity E {\n\
                 enable: Bit in, row: integer in, col: integer in,\n\
                 a: unsigned<8> in, y: unsigned<8> out\n\
             }\n\
             impl E {\n\
                 if enable == '1' {\n\
                     let matrix: [[unsigned<8>; 2]; 2] = [[1, 2], [3, 4]];\n\
                     matrix[row][col] = a;\n\
                     y = matrix[row][col];\n\
                 } else { y = 0; }\n\
             }\n";
    let diagnostics = lower_diags(source);
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.contains("E-P017")),
        "{diagnostics:#?}"
    );
    let design = lower_src(source);
    assert!(design
        .signals
        .iter()
        .all(|signal| !signal.path.contains("matrix")));
    assert!(!design.to_ir_string().contains("Unknown"));
    assert!(design.validate().is_empty(), "{:#?}", design.validate());
}

#[test]
/// A runtime packed index on a block local stays storage-free.
fn runtime_packed_index_on_a_block_local_stays_storage_free() {
    let source = "module m; use std::bits::unsigned; use std::logic::{Bit, Logic};
             entity E {
               enable: Bit in, index: unsigned<5> in, y: Logic out
             }
             impl E {
               if enable == '1' {
                 let word: unsigned<15..8> = 0;
                 word[index] = '1';
                 y = word[index];
               } else { y = '0'; }
             }";
    let diagnostics = lower_diags(source);
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.contains("E-P017")),
        "{diagnostics:#?}"
    );
    let design = lower_src(source);
    assert!(design
        .signals
        .iter()
        .all(|signal| !signal.path.ends_with(".word")));
    assert!(!design.to_ir_string().contains("Unknown"));
    assert!(design.validate().is_empty(), "{:#?}", design.validate());
}

#[test]
/// Nested generic type arguments preserve the recursive layout.
fn nested_generic_type_arguments_preserve_recursive_layout() {
    let design = lower_src(
        "module m;\n\
             struct Box<T> { value: T }\n\
             struct Pair<T, U> { left: T, right: U }\n\
             entity Pass<T> { input: T in, output: T out }\n\
             impl<T> Pass<T> { output = input; }\n\
             entity E {\n\
                 nested: Box<Box<unsigned<8>>> in,\n\
                 named: Pair<U = Box<unsigned<16>>, T = Box<Box<unsigned<8>>>> in,\n\
                 y: unsigned<8> out,\n\
             }\n\
             impl E {\n\
                 let passed: Box<Box<unsigned<8>>>;\n\
                 let pass: Pass<Box<Box<unsigned<8>>>> = {\n\
                     .input = nested, .output = passed,\n\
                 };\n\
                 y = passed.value.value;\n\
             }\n",
    );
    let leaf = design
        .signals
        .iter()
        .find(|signal| signal.path.ends_with(".nested.value.value"))
        .expect("the nested generic field should flatten to one leaf");
    assert_eq!(leaf.width, 8);
    let named_left = design
        .signals
        .iter()
        .find(|signal| signal.path.ends_with(".named.left.value.value"))
        .expect("the named T argument should bind independently of order");
    let named_right = design
        .signals
        .iter()
        .find(|signal| signal.path.ends_with(".named.right.value"))
        .expect("the named U argument should bind independently of order");
    assert_eq!(named_left.width, 8);
    assert_eq!(named_right.width, 16);
    assert!(design.signals.iter().any(|signal| {
        signal.path.contains(".pass.")
            && signal.path.ends_with(".input.value.value")
            && signal.width == 8
    }));
    assert!(!design.to_ir_string().contains("Unknown"));
}

#[test]
/// The design persists recursive concrete source layouts for its values.
fn design_persists_recursive_concrete_source_layouts() {
    let design = lower_src(
        "module m;\n\
             struct Header { flag: Bit, code: unsigned<7..0> }\n\
             struct Packet<T> { header: Header, payload: T }\n\
             entity E {\n\
                 packets: [Packet<unsigned<16>>; 3..1] in,\n\
                 count: integer<-3..4> in,\n\
             }\n\
             impl E {}\n",
    );

    let packets = design
        .source_layouts
        .get("E.packets")
        .expect("the array keeps its layout");
    assert_eq!(
        packets.index_range(),
        Some(LayoutRange { left: 3, right: 1 })
    );
    // An array of structs is one signal, each element in a 128-bit field: a
    // bit, eight digits and their 24-bit companion, sixteen digits and
    // their 48-bit one, 97 bits.
    assert_eq!(packets.bit_width(), Some(384));
    assert_eq!(packets.leaf_count(), Some(1));
    let Some(element) = packets.composite_element() else {
        panic!("packets should be an array of structs in fields: {packets:#?}");
    };
    let LayoutKind::Struct { name, fields, .. } = &element.kind else {
        panic!("the array element should retain Packet: {element:#?}");
    };
    assert_eq!(name, "Packet");
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        ["header", "payload"]
    );
    assert!(matches!(
        fields[1].layout.kind,
        LayoutKind::Packed {
            width: 16,
            range: Some(LayoutRange { left: 15, right: 0 }),
            ..
        }
    ));

    let LayoutKind::Struct { fields: header, .. } = &fields[0].layout.kind else {
        panic!("the header should retain Header: {:#?}", fields[0].layout);
    };
    assert!(matches!(
        header[1].layout.kind,
        LayoutKind::Packed {
            width: 8,
            range: Some(LayoutRange { left: 7, right: 0 }),
            ..
        }
    ));

    let count = design
        .source_layouts
        .get("E.count")
        .expect("ranged integer");
    assert!(matches!(
        count.kind,
        LayoutKind::Scalar {
            width: 4,
            domain: ScalarDomain::Integer,
            value_range: Some((-3, 4)),
            ..
        }
    ));
}

#[test]
/// Testbench locals persist layouts without becoming hardware signals.
fn testbench_locals_persist_layouts_without_becoming_hardware_signals() {
    let design = lower_src(
        "module m;\n\
             struct Pair<T> { left: T, right: T }\n\
             #[test] entity T {}\n\
             impl T {\n\
                 let pairs: [Pair<unsigned<8>>; 2..1] = [\n\
                     { .left = 1, .right = 2 },\n\
                     { .left = 3, .right = 4 },\n\
                 ];\n\
             }\n",
    );

    let root = design
        .source_layouts
        .get("T.pairs")
        .expect("testbench local should retain its concrete layout");
    // One value, each element in a 64-bit field: eight digits and their
    // companion, twice.
    assert_eq!(root.bit_width(), Some(128));
    assert_eq!(root.leaf_count(), Some(1));
    assert_eq!(root.index_range(), Some(LayoutRange { left: 2, right: 1 }));
    let element = root
        .composite_element()
        .expect("an array of structs in fields");
    let LayoutKind::Struct { fields, .. } = &element.kind else {
        panic!("the element should retain Pair: {element:#?}");
    };
    assert!(matches!(
        fields[0].layout.kind,
        LayoutKind::Packed { width: 8, .. }
    ));
    assert!(design
        .signals
        .iter()
        .all(|signal| !signal.path.contains("pairs")));
}

/// A character literal the checker typed `Char` is its Unicode code point in
/// every value position. Only initializers (`let c: Char = 'A'`) and
/// comparison operands (`c == 'A'`) knew that; everywhere else the literal
/// fell through to the logic-literal placeholder, and `'A'` -- no `Logic`
/// value -- resolved to 0. So `integer('A')` read 0, and `std::text`'s
/// `unicode('A')`/`ascii('A')` returned 0 in hardware.
#[test]
fn a_char_literal_is_its_code_point_in_any_value_position() {
    let d = lower_src(
        "module m;\n\
         fn code(c: Char) -> integer { return integer(c); }\n\
         entity H { a: integer out, b: integer out, l: Logic out }\n\
         impl H {\n\
             a = integer('A');\n\
             b = code('B');\n\
             l = '1';\n\
         }",
    );
    // The character a value is the integer of, through any calls: its code
    // point, as a character is stored.
    let character = |name: &str| {
        let values = &d.process_ir.values;
        let mut kind = written_kind(&d, &format!("H.{name}"));
        loop {
            match kind {
                ProcessValueKind::RawResize { operand }
                | ProcessValueKind::InlineCall { operand, .. } => {
                    kind = values[operand.0 as usize].kind.clone()
                }
                other => return other,
            }
        }
    };
    assert!(
        matches!(character("a"), ProcessValueKind::Char('A')),
        "integer('A'): {:?}",
        character("a")
    );
    assert!(
        matches!(character("b"), ProcessValueKind::Char('B')),
        "code('B'): {:?}",
        character("b")
    );
    // A literal in a `Logic` context is still the logic value, not a
    // character.
    assert!(
        !matches!(character("l"), ProcessValueKind::Char(_)),
        "l = '1': {:?}",
        character("l")
    );
}
