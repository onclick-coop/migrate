//! The "must NOT compile" half of the type-safety claims. Every guarantee
//! this crate advertises at compile time is pinned here; the passing halves
//! live in derive_smoke.rs / worked_example.rs.

#[test]
fn compile_fail() {
    // Blessed stderr is toolchain-specific, so CI runs this suite in a
    // separate job on a PINNED toolchain (see ci.yml) and skips it in the
    // @stable job via this env var. Locally it always runs — dev machines
    // are where re-blessing happens.
    if std::env::var_os("TYPEMIGRATE_SKIP_TRYBUILD").is_some() {
        eprintln!("skipping compile-fail suite (TYPEMIGRATE_SKIP_TRYBUILD set)");
        return;
    }
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile_fail/*.rs");
}
