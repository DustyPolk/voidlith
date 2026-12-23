//! Pure-CPU seam test verifying `Localization::load_dir` reads flat locale JSON tables from a
//! mounted `voidlith_sim::files::Pack` (separate binary so `files::mount`'s `OnceLock` is isolated).

use voidlith_sim::files::{Pack, mount};
use voidlith_sim::locale::Localization;

#[test]
fn loads_locales_from_mounted_asset_pack() {
    let mut pack = Pack::new();
    pack.insert(
        "virtual_pack/lang/en.json",
        br#"{ "title": "Voidlith", "coins": "Coins: {n}" }"#.to_vec(),
    );
    pack.insert(
        "virtual_pack/lang/es.json",
        br#"{ "title": "Motor Rust", "coins": "Monedas: {n}" }"#.to_vec(),
    );
    mount(pack).expect("mount asset pack");

    let mut loc = Localization::load_dir("virtual_pack/lang", "en").expect("load locales from mounted pack");
    assert_eq!(loc.available_locales(), vec!["en", "es"]);
    assert_eq!(loc.tr("title", &[]), "Voidlith");
    assert_eq!(loc.tr("coins", &[("n", "9")]), "Coins: 9");

    loc.set_language("es");
    assert_eq!(loc.tr("title", &[]), "Motor Rust");
    assert_eq!(loc.tr("coins", &[("n", "9")]), "Monedas: 9");
}
