//! The `Tool` trait and the glue `package!` uses to describe and call tools.

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;

use crate::bindings::aomi::package::types::{Outcome as WitOutcome, ToolDef};
use crate::{Ctx, Outcome, Result, ToolAudience, err};

/// One tool of a package. The host exposes it as `<package>_<NAME>`.
pub trait Tool {
    /// Short name, `[a-z0-9_]`.
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    /// `Model` tools are in the model's catalogue; `Direct` tools are called
    /// only by channel shortcuts and buttons.
    const AUDIENCE: ToolAudience = ToolAudience::Model;
    /// Set on a tool named by [`Outcome::then`], on a `sign` or a `stage`
    /// outcome; it reads [`Ctx::continuation`].
    const CONTINUATION: bool = false;
    /// Whether the tool places orders or changes state off-chain (read-only
    /// agents refuse a writing tool). `None` is unclassified: it counts as
    /// writing when the package reaches any network host.
    const WRITES: Option<bool> = None;
    /// Bundle path of an SVG for the tool's rows (it must be in the bundle,
    /// such as the package icon); the package icon when `None`.
    const ICON: Option<&'static str> = None;
    /// The arguments; their JSON Schema is what `describe` reports.
    type Args: DeserializeOwned + JsonSchema;

    /// The JSON Schema of what [`Tool::run`] returns: the value of an
    /// [`Outcome::data`], or the summary of an [`Outcome::stage`] or
    /// [`Outcome::sign`] (not the transactions or the request). For a type the
    /// tool serializes, that is [`output_schema::<T>()`](crate::output_schema).
    /// Name the fields at the root: a release whose output is untyped as a
    /// whole is refused. A field that passes an upstream reply through may be a
    /// `serde_json::Value`.
    fn output_schema() -> serde_json::Value;

    async fn run(args: Self::Args, ctx: &Ctx) -> Result<Outcome>;
}

/// The JSON Schema (draft 2020-12) of `T` as serde serializes it, for
/// [`Tool::output_schema`].
pub fn output_schema<T: JsonSchema + ?Sized>() -> serde_json::Value {
    SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// The reserved key of a `describe()` schema that holds the output schema. The
/// host takes it out (`aomi_spec::split_tool_schema`) before it reads the
/// arguments' schema.
const OUTPUT_SCHEMA_KEY: &str = "x-aomi-output";

impl ToolDef {
    /// The definition `describe` reports for `T`.
    pub fn of<T: Tool>() -> Self {
        let mut schema = schemars::schema_for!(T::Args);
        schema.insert(OUTPUT_SCHEMA_KEY.into(), T::output_schema());
        Self {
            name: T::NAME.into(),
            description: T::DESCRIPTION.into(),
            schema: schema.as_value().to_string(),
            audience: T::AUDIENCE,
            continuation: T::CONTINUATION,
            writes: T::WRITES,
            icon: T::ICON.map(Into::into),
        }
    }
}

/// Deserializes `args`, runs `T` and maps the outcome to its WIT form; with
/// feature `trace`, then hands the outcome's trace summary to the host.
pub async fn call<T: Tool>(args: &str, ctx: &Ctx) -> Result<WitOutcome> {
    let args = serde_json::from_str(args).map_err(|e| err("invalid_args", e.to_string()))?;
    let outcome = T::run(args, ctx).await?;
    let trace = outcome.trace.clone();
    let wit = outcome.wit()?;
    if let Some(summary) = &trace {
        crate::trace::emit(summary);
    }
    Ok(wit)
}
