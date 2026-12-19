//! Check package position descriptors locally, without any host connections.
use anyhow::{Result, ensure};
use std::{env, fs, path::Path};
fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    ensure!(
        (1..=2).contains(&args.len()),
        "usage: position-check DIRECTORY [DERIVED.json]"
    );
    let bindings = aomi_spec::position::check_directory(Path::new(&args[0]))?;
    if let Some(result) = args.get(1) {
        bindings.check_result(&serde_json::from_slice(&fs::read(result)?)?)?;
    }
    println!(
        "Valid v1 descriptors · {} bindings",
        bindings.required.len()
    );
    Ok(())
}
