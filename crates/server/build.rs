//! Recompile when migrations change because `sqlx::migrate!` embeds them at build time.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
