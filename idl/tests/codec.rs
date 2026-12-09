//! The encoder, the decoder and the type check agree (RV-SDK4 C2, C3): a
//! value the encoder writes decodes to itself, a value one refuses the
//! other refuses, and a type the check accepts is one both read.

use aomi_idl::{Idl, WalkError, account_type, check_type, decode_account_fields, encode_value};
use serde_json::{Value, json};

/// An IDL with account `Account` of `fields`, and `types`.
fn idl(fields: Value, types: Value) -> Idl {
    Idl::from_value(json!({
        "name": "test", "version": "0.1.0", "framework": "anchor", "instructions": [],
        "accounts": [{ "name": "Account", "discriminator": [1, 2, 3, 4, 5, 6, 7, 8],
            "type": { "kind": "struct", "fields": fields } }],
        "types": types,
    }))
    .unwrap()
}

/// `value` encoded as the account, then decoded: the bytes, or the first
/// side that refuses it.
fn round_trip(idl: &Idl, value: &Value) -> Result<Vec<u8>, String> {
    let ty = account_type(idl, "Account").map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    encode_value(idl, &mut bytes, ty, value, "account").map_err(|e| format!("encode: {e}"))?;
    let decoded =
        decode_account_fields(idl, "Account", &bytes).map_err(|e| format!("decode: {e}"))?;
    assert_eq!(&decoded, value, "decodes to what was encoded");
    Ok(bytes)
}

/// C2: options are wrappers, not references: 17 of them around a byte
/// pass the type check, and encode and decode alike.
#[test]
fn options_count_toward_no_reference_budget() {
    let mut ty = json!("u8");
    for _ in 0..17 {
        ty = json!({ "option": ty });
    }
    let idl = idl(json!([{ "name": "deep", "type": ty }]), json!([]));
    check_type(&idl.types, account_type(&idl, "Account").unwrap()).unwrap();
    let bytes = round_trip(&idl, &json!({ "deep": 7 })).unwrap();
    assert_eq!(bytes.len(), 18);
}

/// C2: the type check follows every reference a value can reach: enum
/// payloads and structs at any depth, not only what a title can show.
#[test]
fn the_type_check_reaches_every_reference() {
    let missing = json!({ "defined": "Missing" });
    let mut deep = json!({ "kind": "struct", "fields": [{ "name": "x", "type": missing }] });
    for _ in 0..6 {
        deep = json!({ "kind": "struct", "fields": [{ "name": "x", "type": deep }] });
    }
    for (what, ty) in [
        (
            "enum payload",
            json!({ "kind": "enum", "variants": [{ "name": "A" }, { "name": "B", "fields": [{ "name": "x", "type": missing }] }] }),
        ),
        (
            "tuple variant",
            json!({ "kind": "enum", "variants": [{ "name": "B", "fields": [missing] }] }),
        ),
        ("deep struct", deep),
        ("vec", json!({ "vec": missing })),
        ("array", json!({ "array": [missing, 2] })),
    ] {
        let idl = idl(json!([{ "name": "f", "type": ty }]), json!([]));
        let error = check_type(&idl.types, account_type(&idl, "Account").unwrap());
        assert!(
            matches!(error, Err(WalkError::UnknownDefined(ref name)) if name == "Missing"),
            "{what}: {error:?}"
        );
    }
    // A recursive struct is a type (finite data), a pure alias cycle is not.
    let node = json!([{ "name": "Node", "type": { "kind": "struct", "fields": [{ "name": "next", "type": { "option": { "defined": "Node" } } }] } }]);
    let recursive = idl(
        json!([{ "name": "n", "type": { "defined": "Node" } }]),
        node,
    );
    check_type(
        &recursive.types,
        account_type(&recursive, "Account").unwrap(),
    )
    .unwrap();
    let cycle = json!([{ "name": "Loop", "type": { "option": { "defined": "Loop" } } }]);
    let idl = idl(
        json!([{ "name": "l", "type": { "defined": "Loop" } }]),
        cycle,
    );
    let error = check_type(&idl.types, account_type(&idl, "Account").unwrap());
    assert!(
        matches!(error, Err(WalkError::TooManyReferences(_))),
        "{error:?}"
    );
}

/// C3: elements of no width (empty structs) are elements: a fixed array
/// or vec of them encodes to no bytes and decodes back.
#[test]
fn elements_of_no_width_round_trip() {
    let empty = json!([{ "name": "Empty", "type": { "kind": "struct", "fields": [] } }]);
    let fields = json!([
        { "name": "fixed", "type": { "array": [{ "defined": "Empty" }, 2] } },
        { "name": "listed", "type": { "vec": { "defined": "Empty" } } },
    ]);
    let idl = idl(fields, empty);
    let bytes = round_trip(&idl, &json!({ "fixed": [{}, {}], "listed": [{}, {}, {}] })).unwrap();
    assert_eq!(bytes, [3, 0, 0, 0]);
}

/// C3: the elements of no width one decode reads are bounded, apart from
/// the bytes; the encoder holds the same bound, so neither writes what the
/// other refuses.
#[test]
fn elements_of_no_width_are_bounded_alike() {
    let empty = json!([{ "name": "Empty", "type": { "kind": "struct", "fields": [] } }]);
    let huge = json!([{ "name": "xs", "type": { "array": [{ "defined": "Empty" }, 1_000_000_000_000u64] } }]);
    let idl_huge = idl(huge, empty.clone());
    let error = decode_account_fields(&idl_huge, "Account", &[]).unwrap_err();
    assert!(matches!(error, WalkError::TooManyElements), "{error}");
    // A vec's untrusted length of empties: bounded too.
    let listed = idl(
        json!([{ "name": "xs", "type": { "vec": { "defined": "Empty" } } }]),
        empty,
    );
    let error = decode_account_fields(&listed, "Account", &u32::MAX.to_le_bytes()).unwrap_err();
    assert!(matches!(error, WalkError::TooManyElements), "{error}");
    let many = json!({ "xs": vec![json!({}); 100_000] });
    let error = round_trip(&listed, &many).unwrap_err();
    assert!(error.starts_with("encode:"), "{error}");
}

/// The encoder nests no deeper than the decoder reads.
#[test]
fn the_encoder_nests_as_deep_as_the_decoder() {
    let node = json!([{ "name": "Node", "type": { "kind": "struct", "fields": [{ "name": "next", "type": { "option": { "defined": "Node" } } }] } }]);
    let idl = idl(
        json!([{ "name": "next", "type": { "option": { "defined": "Node" } } }]),
        node,
    );
    let nested = |depth: usize| {
        let mut value = json!({ "next": null });
        for _ in 0..depth {
            value = json!({ "next": value });
        }
        value
    };
    // `nested(d)` is d present options, then an absent one: as bytes, d
    // ones and a zero. Each depth encodes exactly when it decodes.
    let ty = account_type(&idl, "Account").unwrap();
    for depth in 0..64 {
        let mut bytes = vec![1; depth];
        bytes.push(0);
        let decodes = decode_account_fields(&idl, "Account", &bytes).is_ok();
        let encodes = encode_value(&idl, &mut Vec::new(), ty, &nested(depth), "account").is_ok();
        assert_eq!(encodes, decodes, "depth {depth}");
        if encodes {
            round_trip(&idl, &nested(depth)).unwrap();
        }
    }
    let error = round_trip(&idl, &nested(100)).unwrap_err();
    assert!(error.starts_with("encode:"), "{error}");
}
