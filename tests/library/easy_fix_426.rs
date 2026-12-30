//! Regression tests for issue #426.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_fix_426_{}", std::process::id()));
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
fn vec_push_and_store_aggregate_literals() {
    let out = run(
        "vec_agg_lit_426",
        r#"module vec_agg_lit_426;

struct Point { pub x: integer, pub y: integer }

#[test]
entity Tb {}
impl Tb {
    process {
        let pts: Vec<Point> = [];
        pts.push(Point { .x = 10, .y = 20 });
        pts.push(Point { .x = 30, .y = 40 });
        pts[0] = Point { .x = 100, .y = 200 };
        assert!(pts[0].x == 100 and pts[0].y == 200 and pts[1].x == 30 and pts[1].y == 40);

        let pairs: Vec<(integer, integer)> = [];
        pairs.push((1, 2));
        pairs.push((3, 4));
        pairs[1] = (30, 40);
        assert!(pairs[0].0 == 1 and pairs[0].1 == 2 and pairs[1].0 == 30 and pairs[1].1 == 40);

        let rows: Vec<[integer; 2]> = [];
        rows.push([5, 6]);
        rows[0] = [50, 60];
        assert!(rows[0][0] == 50 and rows[0][1] == 60);

        print!("ok426");
    }
}
"#,
    );
    assert!(out.contains("ok426"), "{out}");
}
