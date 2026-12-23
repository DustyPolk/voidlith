use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VOIDLITH_EMBED_PACK");
    let pack = match std::env::var_os("VOIDLITH_EMBED_PACK").filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = std::path::absolute(PathBuf::from(p)).expect("an absolute path for VOIDLITH_EMBED_PACK");
            assert!(p.is_file(), "VOIDLITH_EMBED_PACK names {}, which is not a file", p.display());
            println!("cargo:rerun-if-changed={}", p.display());
            p
        }
        None => {
            let empty = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("no-embedded.pack");
            std::fs::write(&empty, []).expect("writing an empty pack to OUT_DIR");
            empty
        }
    };
    println!("cargo:rustc-env=VOIDLITH_EMBEDDED_PACK={}", pack.display());
}
