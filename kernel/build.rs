use std::env;
use std::process::Command;

fn main() {
    let out_dir = env::var("OUT_DIR").unwrap();
    let obj = format!("{}/trampoline.o", out_dir);

    let status = Command::new("nasm")
        .args(["-f", "elf64", "src/trampoline.asm", "-o", &obj])
        .status()
        .expect("nasm not found — install with: sudo pacman -S nasm");

    assert!(status.success(), "nasm failed to assemble trampoline.asm");

    let ap_obj = format!("{}/ap_trampoline.bin", out_dir);
    let status = Command::new("nasm")
        .args(["-f", "bin", "src/ap_trampoline.asm", "-o", &ap_obj])
        .status()
        .expect("nasm not found — install with: sudo pacman -S nasm");
    assert!(status.success(), "nasm failed to assemble ap_trampoline.asm");

    // Link the assembled object into the final kernel binary
    println!("cargo:rustc-link-arg={}", obj);
    println!("cargo:rerun-if-changed=src/trampoline.asm");
    println!("cargo:rerun-if-changed=src/ap_trampoline.asm");
    println!("cargo:rerun-if-changed=build.rs");
}
