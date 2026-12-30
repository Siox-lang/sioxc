//! Regression tests for issue #848.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fix_848_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    assert!(
        output.status.success(),
        "test binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace('\n', "")
}

#[test]
fn vec_string_and_vec_vec_array_literal_initializers_work() {
    let out1 = run(
        "vec_lit_848_vs",
        r#"module vec_lit_848_vs;
#[test]
entity Tb {}
impl Tb {
    process {
        let vs: Vec<String> = ["aa", "bb"];
        assert!(vs.len() == 2 and vs[0] == "aa" and vs[1] == "bb");
        print!("ok1");
    }
}
"#,
    );
    assert!(out1.contains("ok1"), "{out1}");

    let out2 = run(
        "vec_lit_848_vs_var",
        r#"module vec_lit_848_vs_var;
#[test]
entity Tb {}
impl Tb {
    process {
        let vs_var: Vec<String> = ["a", "", "hello"];
        assert!(vs_var.len() == 3 and vs_var[0] == "a" and vs_var[1] == "" and vs_var[2] == "hello");
        print!("ok2");
    }
}
"#,
    );
    assert!(out2.contains("ok2"), "{out2}");

    let out3 = run(
        "vec_lit_848_vv",
        r#"module vec_lit_848_vv;
#[test]
entity Tb {}
impl Tb {
    process {
        let vv: Vec<Vec<integer>> = [[1, 2], [3, 4, 5]];
        assert!(vv.len() == 2 and vv[0].len() == 2 and vv[1].len() == 3);
        assert!(vv[0][0] == 1 and vv[0][1] == 2 and vv[1][2] == 5);
        print!("ok3");
    }
}
"#,
    );
    assert!(out3.contains("ok3"), "{out3}");

    let out4 = run(
        "vec_lit_848_vvs",
        r#"module vec_lit_848_vvs;
#[test]
entity Tb {}
impl Tb {
    process {
        let vvs: Vec<Vec<String>> = [["x"], ["yy", "zzz"]];
        assert!(vvs.len() == 2 and vvs[0][0] == "x" and vvs[1][1] == "zzz");
        print!("ok4");
    }
}
"#,
    );
    assert!(out4.contains("ok4"), "{out4}");
}

#[test]
fn option_vec_formats_payload() {
    let out = run(
        "opt_vec_print_848",
        r#"module opt_vec_print_848;

#[test]
entity Tb {}
impl Tb {
    process {
        let v: Vec<integer> = [10, 20, 30];
        let ov: Option<Vec<integer>> = Some(v);
        let nv: Option<Vec<integer>> = None;
        print!("ov='{}' nv='{}'", ov, nv);
    }
}
"#,
    );
    assert!(
        out.contains("ov='Some([10, 20, 30])'") && out.contains("nv='None'"),
        "{out}"
    );
}
