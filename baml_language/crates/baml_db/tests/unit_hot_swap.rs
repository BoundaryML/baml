//! A unit's bytes do not depend on whether the process has hot swapping on.
//!
//! Hot swapping is a switch of the whole process that cannot be turned back
//! off, so this is the only test of its binary.

use std::collections::BTreeMap;

use baml_db::{
    ClaimedIdentity, PackageClaim, SourcePath,
    unit::{FullGraph, UnitInput, UnitParts, compile_unit, language_interfaces},
};

/// Calls within the package that pass allocations along, which is what hot
/// swapping changes the treatment of where it changes anything.
const SOURCE: &str = "\
class Point { x: int }
function make(x: int) -> Point { Point { x: x } }
function read(p: Point) -> int { p.x }
function keep(ps: Point[], p: Point) -> Point[] { ps.push(p); ps }
function run() -> int {
    let kept = keep([], make(1));
    read(make(2)) + kept.length()
}
";

#[test]
fn hot_swapping_changes_no_byte_of_a_unit() {
    let input = UnitInput::new(UnitParts {
        claim: PackageClaim {
            identity: ClaimedIdentity {
                name: Some("lib".to_owned()),
                ..ClaimedIdentity::default()
            },
            version: None,
        },
        files: BTreeMap::from([(SourcePath::new("lib.baml").unwrap(), SOURCE.to_owned())]),
        language: language_interfaces(),
        graph: FullGraph::<u32>::default()
            .sparse(&BTreeMap::new())
            .unwrap()
            .0,
        ..UnitParts::default()
    })
    .unwrap();
    let off = compile_unit(&input).unwrap_or_else(|errors| panic!("{errors:#?}"));
    baml_env::set_hotswap_enabled();
    let on = compile_unit(&input).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert!(off.bmeta == on.bmeta, "`.bmeta` differs");
    assert!(off.bcu == on.bcu, "`.bcu` differs");
}
