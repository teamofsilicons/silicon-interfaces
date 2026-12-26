// The program contains the files in migrations/, so a new one means a new build.
fn main() {
    println!("cargo:rerun-if-changed=../../migrations");
}
