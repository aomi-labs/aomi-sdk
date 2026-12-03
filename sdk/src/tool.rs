//! The `Tool` trait and the glue `package!` uses to describe and call tools.

use schemars::JsonSchema;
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
    /// The arguments; their JSON Schema is what `describe` reports.
    type Args: DeserializeOwned + JsonSchema;

    async fn run(args: Self::Args, ctx: &Ctx) -> Result<Outcome>;

    /// The JSON Schema of the `data` value it returns, so its `[tools.<name>]
    /// title` may name `{result.<field>}`: `aomi_sdk::result_schema::<Out>()`.
    /// `describe` reports it under the schema's `x-aomi`; the host strips it
    /// before a model sees the tool.
    fn result_schema() -> Option<schemars::Schema> {
        None
    }
}

/// `T`'s JSON Schema with every definition inlined, for
/// [`Tool::result_schema`].
pub fn result_schema<T: JsonSchema>() -> Option<schemars::Schema> {
    let settings = schemars::generate::SchemaSettings::draft2020_12().with(|s| {
        s.inline_subschemas = true;
    });
    Some(settings.into_generator().into_root_schema_for::<T>())
}

impl ToolDef {
    /// The definition `describe` reports for `T`.
    pub fn of<T: Tool>() -> Self {
        Self {
            name: T::NAME.into(),
            description: T::DESCRIPTION.into(),
            schema: schema::<T>().to_string(),
            audience: T::AUDIENCE,
            continuation: T::CONTINUATION,
        }
    }
}

/// The arguments' schema, with the result's under `x-aomi` when `T` has one.
fn schema<T: Tool>() -> serde_json::Value {
    let mut schema = schemars::schema_for!(T::Args).to_value();
    if let (Some(result), Some(object)) = (T::result_schema(), schema.as_object_mut()) {
        let result = serde_json::json!({ "result": result.to_value() });
        object.insert("x-aomi".to_owned(), result);
    }
    schema
}

/// Deserializes `args`, runs `T` and maps the outcome to its WIT form.
pub async fn call<T: Tool>(args: &str, ctx: &Ctx) -> Result<WitOutcome> {
    let args = serde_json::from_str(args).map_err(|e| err("invalid_args", e.to_string()))?;
    T::run(args, ctx).await?.wit()
}
