// GNU-тулчейн без MSVC не содержит libimm32.a, которую линкует miniquad.
// Кладём её import-библиотеку (из крейта winapi) в libs/ и говорим линкеру искать там.
fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("libs");
    println!("cargo:rustc-link-search=native={}", dir.display());
}
