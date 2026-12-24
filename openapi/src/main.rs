use clap::{Parser, Subcommand};
use eyre::Result;
use std::process::ExitCode;

mod client;
mod new;
mod spec_load;
mod specs;
mod test_schema;
mod tighten;
mod tool;

#[derive(Parser)]
#[command(
    name = "aomi-openapi",
    version,
    about = "Generate Aomi package API clients and tool stubs from OpenAPI specs"
)]
struct Cli {
    /// The project root (the folder with the root `aomi.yaml`); by default
    /// the nearest one up from here, else the Cargo workspace root.
    #[arg(long, global = true)]
    root: Option<std::path::PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Discover or fetch the OpenAPI spec of a package's API and write it to its spec path.
    GenSpecs(specs::GenSpecsArgs),
    /// Generate a Rust client from an OpenAPI spec into packages/<name>/src/client/ or crates/clients/<name>/.
    GenClient(client::GenClientArgs),
    /// Scaffold an Aomi package from a generated client into packages/<name>/.
    GenTool(tool::GenToolArgs),
    /// Validate a spec against the live API using Schemathesis (auto-detected runner).
    TestSchema(test_schema::TestSchemaArgs),
    /// A new package from an API's OpenAPI spec: gen-specs → gen-client →
    /// gen-tool → cargo build, listed in the root `aomi.yaml`.
    New(new::NewArgs),
    /// Tighten a spec's `additionalProperties: true` response bodies by inferring
    /// schemas from real captured JSON samples in the spec's `.samples/` directory.
    TightenSpec(tighten::TightenSpecArgs),
}

/// `gen-specs` and `new` exit with this when no searched source has a spec.
/// Every other failure exits with 1, or with 2 for bad arguments.
const EXIT_SPEC_NOT_FOUND: u8 = 3;

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e:?}");
            match e.is::<specs::NotFound>() {
                true => ExitCode::from(EXIT_SPEC_NOT_FOUND),
                false => ExitCode::FAILURE,
            }
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    if let Some(root) = cli.root {
        specs::set_root(root);
    }
    match cli.cmd {
        Cmd::GenSpecs(args) => specs::run(args),
        Cmd::GenClient(args) => client::run(args),
        Cmd::GenTool(args) => tool::run(args),
        Cmd::TestSchema(args) => test_schema::run(args),
        Cmd::New(args) => new::run(args),
        Cmd::TightenSpec(args) => tighten::run(args),
    }
}
