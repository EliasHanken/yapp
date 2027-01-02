//! `sqlx::migrate!` puts the migrations in the program, and the compiler only notices changes
//! in files it has read: without this, a new one was missing until something else changed.

fn main() {
    println!("cargo::rerun-if-changed=migrations");
}
