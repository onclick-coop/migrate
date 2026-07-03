//! The "must NOT compile" half of the type-safety claims. Every guarantee
//! this crate advertises at compile time is pinned here; the passing halves
//! live in derive_smoke.rs / worked_example.rs.

#[test]
fn compile_fail() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
