fn main() {
    // Один и тот же heap.rs собирается для no_std и для порта стандартной библиотеки.
    println!(r#"cargo:rustc-check-cfg=cfg(target_os, values("potompridumau"))"#);
    println!("cargo:rerun-if-changed=linker.ld");
    println!(
        "cargo:rustc-link-arg-bin=hello=-T{}/linker.ld",
        env!("CARGO_MANIFEST_DIR")
    );
}
