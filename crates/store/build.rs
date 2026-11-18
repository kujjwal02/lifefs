//! `sqlx::migrate!` embeds the migrations at compile time, but cargo does not watch the folder.
//! Without this, a new migration file leaves the built binaries on the old set, and they refuse
//! a database that has the new one applied.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
