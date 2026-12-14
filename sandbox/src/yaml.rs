//! The YAML of `aomi.yaml`, read with `saphyr-parser` (a maintained YAML 1.2
//! parser; `serde_yaml` is archived). The parser's events build a [`Node`]
//! tree that keeps map order and each scalar's style, so the reader can hold
//! the file's own rules that plain YAML resolution would hide: an EVM address
//! must be a quoted string (YAML reads an unquoted `0x…` as a number), keys
//! are unique, and there are no anchors, aliases or tags. [`Node`] is a serde
//! [`Deserializer`](serde::Deserializer), and `serde_path_to_error` names the
//! key path of any type error.

use std::fmt;

use saphyr_parser::{Event, Parser, ScalarStyle};
use serde::de::{self, DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::forward_to_deserialize_any;

/// One YAML value, maps in file order.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The node as JSON (map order is lost).
    pub fn json(&self) -> serde_json::Value {
        use serde_json::Value;
        match self {
            Node::Null => Value::Null,
            Node::Bool(b) => Value::Bool(*b),
            Node::Int(i) => Value::from(*i),
            Node::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
            Node::Str(s) => Value::String(s.clone()),
            Node::Seq(items) => Value::Array(items.iter().map(Node::json).collect()),
            Node::Map(entries) => {
                Value::Object(entries.iter().map(|(k, v)| (k.clone(), v.json())).collect())
            }
        }
    }
}

/// Parses one YAML document. Errors are one line with the line number.
pub fn load(text: &str) -> Result<Node, String> {
    let mut events = Vec::new();
    for event in Parser::new_from_str(text) {
        let (event, span) =
            event.map_err(|e| format!("line {}: {}", e.marker().line(), e.info()))?;
        events.push((event, span.start.line()));
    }
    let mut at = 0;
    // StreamStart, DocumentStart
    while at < events.len() && !matches!(events[at].0, Event::DocumentStart(_)) {
        at += 1;
    }
    at += 1;
    if at >= events.len() || matches!(events[at].0, Event::StreamEnd) {
        return Ok(Node::Null);
    }
    let node = build(&events, &mut at, "")?;
    // DocumentEnd, then StreamEnd: a second document is refused.
    if events[at..]
        .iter()
        .any(|(e, _)| matches!(e, Event::DocumentStart(_)))
    {
        return Err("one YAML document only".into());
    }
    Ok(node)
}

fn build(events: &[(Event<'_>, usize)], at: &mut usize, path: &str) -> Result<Node, String> {
    let (event, line) = &events[*at];
    *at += 1;
    let here = |what: &str| {
        let path = if path.is_empty() { "the file" } else { path };
        format!("line {line}: {path}: {what}")
    };
    match event {
        Event::Alias(_) => Err(here("aliases (*name) are not allowed; write the value out")),
        Event::Scalar(_, _, anchor, _)
        | Event::SequenceStart(anchor, _)
        | Event::MappingStart(anchor, _)
            if *anchor != 0 =>
        {
            Err(here("anchors (&name) are not allowed"))
        }
        Event::Scalar(_, _, _, Some(_))
        | Event::SequenceStart(_, Some(_))
        | Event::MappingStart(_, Some(_)) => Err(here("tags (!name) are not allowed")),
        Event::Scalar(text, style, _, None) => scalar(text, *style).map_err(|e| here(&e)),
        Event::SequenceStart(..) => {
            let mut items = Vec::new();
            while !matches!(events[*at].0, Event::SequenceEnd) {
                let child = format!("{path}[{}]", items.len());
                items.push(build(events, at, &child)?);
            }
            *at += 1;
            Ok(Node::Seq(items))
        }
        Event::MappingStart(..) => {
            let mut entries: Vec<(String, Node)> = Vec::new();
            while !matches!(events[*at].0, Event::MappingEnd) {
                let key = match &events[*at] {
                    (Event::Scalar(text, ..), _) => text.to_string(),
                    (_, line) => {
                        return Err(format!("line {line}: {path}: a key must be a plain word"));
                    }
                };
                let key_line = events[*at].1;
                *at += 1;
                let child = match path {
                    "" => key.clone(),
                    _ => format!("{path}.{key}"),
                };
                if entries.iter().any(|(k, _)| *k == key) {
                    return Err(format!(
                        "line {key_line}: {child}: the key is written twice"
                    ));
                }
                let value = build(events, at, &child)?;
                entries.push((key, value));
            }
            *at += 1;
            Ok(Node::Map(entries))
        }
        other => Err(here(&format!("unexpected {other:?}"))),
    }
}

/// YAML 1.2 core-schema resolution of one scalar. Quoted and block scalars
/// are strings; a plain one may be null, a bool, a number or a string, but
/// never `0x…`: an address or hex value must be quoted.
fn scalar(text: &str, style: ScalarStyle) -> Result<Node, String> {
    if style != ScalarStyle::Plain {
        return Ok(Node::Str(text.to_owned()));
    }
    if text.starts_with("0x") || text.starts_with("-0x") || looks_like_base58_key(text) {
        return Err(format!("write \"{text}\" in quotes"));
    }
    Ok(match text {
        "" | "~" | "null" | "Null" | "NULL" => Node::Null,
        "true" | "True" | "TRUE" => Node::Bool(true),
        "false" | "False" | "FALSE" => Node::Bool(false),
        _ => {
            let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                match text.parse::<i64>() {
                    Ok(n) => Node::Int(n),
                    Err(_) => return Err(format!("{text} is too large; write it in quotes")),
                }
            } else if let Some(octal) = text.strip_prefix("0o") {
                i64::from_str_radix(octal, 8)
                    .map(Node::Int)
                    .unwrap_or_else(|_| Node::Str(text.to_owned()))
            } else if is_float(text) {
                Node::Float(
                    text.parse()
                        .map_err(|_| format!("{text} is not a number"))?,
                )
            } else {
                Node::Str(text.to_owned())
            }
        }
    })
}

/// A Solana address written plain: 32 to 44 base58 characters. Addresses
/// are always quoted, like `0x…` ones.
fn looks_like_base58_key(text: &str) -> bool {
    const ALPHABET: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    (32..=44).contains(&text.len()) && text.chars().all(|c| ALPHABET.contains(c))
}

fn is_float(text: &str) -> bool {
    let t = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mantissa, exponent) = match t.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (t, None),
    };
    let mantissa_ok = {
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        (!int.is_empty() || !frac.is_empty())
            && int.bytes().all(|b| b.is_ascii_digit())
            && frac.bytes().all(|b| b.is_ascii_digit())
            && mantissa.contains('.')
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['-', '+']).unwrap_or(e);
        !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
    });
    (mantissa_ok
        || (exponent.is_some()
            && mantissa.bytes().all(|b| b.is_ascii_digit())
            && !mantissa.is_empty()))
        && exponent_ok
}

/// A type error while reading a [`Node`].
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Error(msg.to_string())
    }
}

/// Reads `node` as `T`; an error names the key path (`contracts.pool.abi: …`).
pub fn from_node<T: de::DeserializeOwned>(node: &Node) -> Result<T, String> {
    serde_path_to_error::deserialize(node).map_err(|e| {
        let path = e.path().to_string();
        match path.as_str() {
            "." | "" => e.into_inner().to_string(),
            _ => format!("{path}: {}", e.into_inner()),
        }
    })
}

impl<'de> de::Deserializer<'de> for &'de Node {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Null => visitor.visit_unit(),
            Node::Bool(b) => visitor.visit_bool(*b),
            Node::Int(i) => visitor.visit_i64(*i),
            Node::Float(f) => visitor.visit_f64(*f),
            Node::Str(s) => visitor.visit_borrowed_str(s),
            Node::Seq(items) => visitor.visit_seq(Seq(items.iter())),
            Node::Map(entries) => visitor.visit_map(Map {
                entries: entries.iter(),
                value: None,
            }),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Node::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Node::Str(s) => visitor.visit_enum(s.as_str().into_deserializer()),
            Node::Map(entries) if entries.len() == 1 => visitor.visit_enum(Variant(&entries[0])),
            _ => Err(de::Error::custom("expected a word or a one-key map")),
        }
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

struct Seq<'a>(std::slice::Iter<'a, Node>);

impl<'de> SeqAccess<'de> for Seq<'de> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0.next().map(|n| seed.deserialize(n)).transpose()
    }
}

struct Map<'a> {
    entries: std::slice::Iter<'a, (String, Node)>,
    value: Option<&'a Node>,
}

impl<'de> MapAccess<'de> for Map<'de> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        match self.entries.next() {
            Some((k, v)) => {
                self.value = Some(v);
                seed.deserialize(de::value::BorrowedStrDeserializer::new(k))
                    .map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        seed.deserialize(self.value.take().expect("a value after its key"))
    }
}

struct Variant<'a>(&'a (String, Node));

impl<'de> de::EnumAccess<'de> for Variant<'de> {
    type Error = Error;
    type Variant = Self;
    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), Error> {
        let key = seed.deserialize(de::value::BorrowedStrDeserializer::<Error>::new(&self.0.0))?;
        Ok((key, self))
    }
}

impl<'de> de::VariantAccess<'de> for Variant<'de> {
    type Error = Error;
    fn unit_variant(self) -> Result<(), Error> {
        Err(de::Error::custom("expected a word, not a map"))
    }
    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(&self.0.1)
    }
    fn tuple_variant<V: Visitor<'de>>(self, _: usize, visitor: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_any(&self.0.1, visitor)
    }
    fn struct_variant<V: Visitor<'de>>(
        self,
        _: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_any(&self.0.1, visitor)
    }
}

/// Writes `node` as block YAML that [`load`] reads back to the same node:
/// small maps and lists of plain values on one line, strings quoted
/// whenever plain YAML would read them as something else (always for `0x…`).
pub fn emit(node: &Node) -> String {
    let mut out = String::new();
    match node {
        Node::Map(entries) => block_map(entries, 0, &mut out),
        other => {
            out.push_str(&flow(other));
            out.push('\n');
        }
    }
    out
}

/// Inline width beyond which a map or list goes to block style.
const WIDE: usize = 100;

fn block_map(entries: &[(String, Node)], indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    for (key, value) in entries {
        let key = string(key);
        // Top-level sections are always blocks.
        let top = indent == 0 && matches!(value, Node::Map(e) if !e.is_empty());
        match (!top)
            .then(|| inline(value, indent + key.len() + 2))
            .flatten()
        {
            Some(text) => out.push_str(&format!("{pad}{key}: {text}\n")),
            None => {
                out.push_str(&format!("{pad}{key}:\n"));
                block(value, indent + 2, out);
            }
        }
    }
}

fn block(node: &Node, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match node {
        Node::Map(entries) => block_map(entries, indent, out),
        Node::Seq(items) => {
            for item in items {
                match inline(item, indent + 2) {
                    Some(text) => out.push_str(&format!("{pad}- {text}\n")),
                    None => {
                        // A map item: its first key on the dash line.
                        let mut nested = String::new();
                        block(item, indent + 2, &mut nested);
                        let nested = nested.trim_start().to_owned();
                        out.push_str(&format!("{pad}- {nested}"));
                    }
                }
            }
        }
        other => out.push_str(&format!("{pad}{}\n", flow(other))),
    }
}

/// The node on one line when it is a scalar, or a list or map of scalars
/// that fits.
fn inline(node: &Node, at: usize) -> Option<String> {
    let scalar = |n: &Node| !matches!(n, Node::Seq(_) | Node::Map(_));
    let text = match node {
        Node::Seq(items) if items.iter().all(scalar) => flow(node),
        Node::Map(entries) if entries.is_empty() => "{}".into(),
        Node::Map(entries)
            if entries
                .iter()
                .all(|(_, v)| scalar(v) || matches!(v, Node::Seq(i) if i.iter().all(scalar))) =>
        {
            flow(node)
        }
        Node::Seq(items) if items.is_empty() => "[]".into(),
        Node::Seq(_) | Node::Map(_) => return None,
        other => return Some(flow(other)),
    };
    (at + text.len() <= WIDE).then_some(text)
}

fn flow(node: &Node) -> String {
    match node {
        Node::Null => "null".into(),
        Node::Bool(b) => b.to_string(),
        Node::Int(i) => i.to_string(),
        Node::Float(f) => {
            let text = f.to_string();
            if text.contains('.') || text.contains('e') {
                text
            } else {
                format!("{text}.0")
            }
        }
        Node::Str(s) => string(s),
        Node::Seq(items) => {
            let items: Vec<String> = items.iter().map(flow).collect();
            format!("[{}]", items.join(", "))
        }
        Node::Map(entries) => {
            let entries: Vec<String> = (entries.iter())
                .map(|(k, v)| format!("{}: {}", string(k), flow(v)))
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

/// A string plain when that reads back as the same string anywhere (block
/// or flow), else double-quoted (JSON escapes are valid YAML).
fn string(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_-./$^~+()".contains(c);
    let plain = !s.is_empty()
        && s.chars().all(safe)
        && !s.starts_with(['-', '.', '~'])
        && !s.starts_with("0x")
        && matches!(scalar(s, ScalarStyle::Plain), Ok(Node::Str(ref t)) if t == s);
    match plain {
        true => s.to_owned(),
        false => serde_json::to_string(s).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_reads_back_the_same_node() {
        let text = "package:\n  name: a-b\n  description: \"Swap: fast, cheap.\"\n  version: 1.0.0\n  engine: ^2.0\n  tags: [dex, data]\ncontracts:\n  pool:\n    addresses: { base: \"0xA238Dd80C259a72e81d7e4664a9801593F98d1c5\" }\ncalls:\n  pool:\n    functions:\n      supply: { onBehalfOf: $wallet, mode: [1, 2] }\n      repay: {}\n    payable: [repay]\nempty: \"\"\nnumberish: \"1\"\nflag: \"true\"\nlist:\n  - { host: a.com, rate: 4/1s }\n  - b.com\n";
        let node = load(text).unwrap();
        let again = load(&emit(&node)).unwrap();
        assert_eq!(node, again, "{}", emit(&node));
    }

    #[test]
    fn scalars_resolve_by_the_core_schema_and_addresses_need_quotes() {
        let node = load("a: 1\nb: true\nc: ~\nd: 1.0.0\ne: \"0xAB\"\nf: ^1.0\ng: 2.5\n").unwrap();
        assert_eq!(node.get("a"), Some(&Node::Int(1)));
        assert_eq!(node.get("b"), Some(&Node::Bool(true)));
        assert_eq!(node.get("c"), Some(&Node::Null));
        assert_eq!(node.get("d"), Some(&Node::Str("1.0.0".into())));
        assert_eq!(node.get("e"), Some(&Node::Str("0xAB".into())));
        assert_eq!(node.get("f"), Some(&Node::Str("^1.0".into())));
        assert_eq!(node.get("g"), Some(&Node::Float(2.5)));
        let e = load("mint: JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN\n").unwrap_err();
        assert!(
            e.contains("write \"JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN\" in quotes"),
            "{e}"
        );
        let e = load("pool:\n  ethereum: 0x8787aBcD\n").unwrap_err();
        assert!(
            e.contains("pool.ethereum: write \"0x8787aBcD\" in quotes"),
            "{e}"
        );
        assert!(e.starts_with("line 2"), "{e}");
    }

    #[test]
    fn duplicates_anchors_aliases_and_tags_are_refused() {
        assert!(load("a: 1\na: 2\n").unwrap_err().contains("written twice"));
        assert!(load("a: &x 1\nb: *x\n").unwrap_err().contains("anchors"));
        assert!(load("a: !!str 1\n").unwrap_err().contains("tags"));
    }

    #[test]
    fn maps_keep_file_order() {
        let node = load("z: 1\na: 2\nm: 3\n").unwrap();
        let Node::Map(entries) = node else { panic!() };
        let keys: Vec<_> = entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["z", "a", "m"]);
    }
}
