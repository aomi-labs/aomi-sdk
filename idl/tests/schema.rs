use aomi_idl::{
    AccountMeta, Idl, ProgramSchema, Provenance, SchemaStatus::*, decode_instruction,
    encode_checked, replay_candidate,
};
use serde_json::{Value, json};

fn schema(ix: Value) -> ProgramSchema {
    serde_json::from_value(
        json!({"program_id":"p","format":"prefix","provenance":"verified",
        "deployment":"chain:hash","evidence_refs":["source:1"],"instructions":[ix]}),
    )
    .unwrap()
}

fn empty() -> ProgramSchema {
    schema(json!({"name":"go","prefix":[1],"args":[],"accounts":[],"remaining":false}))
}

fn account() -> AccountMeta {
    AccountMeta {
        pubkey: "key".into(),
        is_signer: true,
        is_writable: false,
    }
}

#[test]
fn incremental_replay_is_stable_and_never_promotes() {
    let mut s = schema(json!({"name":"go","prefix":[1]}));
    s.provenance = Provenance::Candidate;
    let r = replay_candidate(&s, &[], &[1]);
    assert_eq!(r.status, Partial);
    assert_eq!(r.args, None);
    assert_eq!(r.declared_accounts, None);
    assert_eq!(r.reasons.len(), 2);
    s.instructions[0] = empty().instructions.remove(0);
    let restored = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
    let r = replay_candidate(&restored, &[], &[1]);
    assert_eq!(r, replay_candidate(&s, &[], &[1]));
    assert_eq!(r.status, Decoded);
    assert_eq!(r.args, Some(json!({})));
    assert_eq!(r.provenance, Some(Provenance::Candidate));
    assert_eq!(serde_json::to_value(&r).unwrap()["status"], "decoded");
    assert!(encode_checked(&s, &s, "go", &json!({}), &[]).is_err());
    assert!(encode_checked(&s, &empty(), "go", &json!({}), &[]).is_err());
}

#[test]
fn deployment_evidence_and_full_layout_must_match() {
    let good = empty();
    let encode = |s: &ProgramSchema, t: &ProgramSchema| encode_checked(s, t, "go", &json!({}), &[]);
    assert_eq!(encode(&good, &good).unwrap(), [1]);
    let mut forged = good.clone();
    forged.deployment = Some("chain:other".into());
    assert!(encode(&forged, &good).is_err());
    forged = good.clone();
    forged.instructions[0].prefix = vec![2];
    assert!(encode(&forged, &good).is_err());
    for (field, v) in [
        ("deployment", Value::Null),
        ("evidence_refs", json!([])),
        ("unconfirmed_fields", json!(["args"])),
    ] {
        let mut value = serde_json::to_value(&good).unwrap();
        value[field] = v;
        let s = serde_json::from_value(value).unwrap();
        assert!(encode(&s, &s).is_err());
    }
    for field in ["args", "accounts", "remaining"] {
        let mut value = serde_json::to_value(&good).unwrap();
        value["instructions"][0][field] = Value::Null;
        let s = serde_json::from_value(value).unwrap();
        assert!(encode(&s, &s).is_err());
    }
    assert!(encode_checked(&good, &good, "go", &json!({"extra":1}), &[]).is_err());
}

#[test]
fn explicit_long_prefix_ties_and_shadowing() {
    let mut long = empty();
    long.instructions[0].prefix = vec![1; 20];
    long.instructions[0].name = "long".into();
    let mut short = empty();
    short.instructions[0].args = Some(vec![json!({"name":"tail","type":{"array":["u8",19]}})]);
    let data = [1; 20];
    let r = decode_instruction(&[short.clone(), long.clone()], "p", &[], &data);
    assert_eq!(r.name.as_deref(), Some("long"));
    assert_eq!(r.status, Decoded);
    let ambiguous = decode_instruction(
        &[long.clone(), short.clone(), long.clone()],
        "p",
        &[],
        &data,
    );
    assert_eq!(ambiguous.status, Ambiguous);
    assert_eq!(ambiguous.data, data);
    assert!(ambiguous.name.is_none());
    assert_eq!(
        decode_instruction(&[long.clone()], "other", &[], &data).status,
        Undecoded
    );
    short.instructions.extend(long.instructions);
    assert!(encode_checked(&short, &short, "go", &json!({"tail":vec![1;19]}), &[]).is_err());
}

#[test]
fn account_slots_and_privileges_are_checked_independently() {
    let mut s = schema(
        json!({"name":"go","prefix":[1],"args":[],"remaining":false,"accounts":[
            {"name":"payer","signer":true,"writable":false},
            {"name":"maybe","optional":true,"signer":false,"writable":true}
        ]}),
    );
    let replay = |s: &ProgramSchema, a: &[AccountMeta]| replay_candidate(s, a, &[1]);
    assert_eq!(replay(&s, &[]).status, Partial);
    assert_eq!(replay(&s, &[account()]).status, Decoded);
    let bad = [
        AccountMeta {
            is_signer: false,
            ..account()
        },
        account(),
    ];
    let r = replay(&s, &bad);
    assert_eq!(r.status, Partial);
    assert_eq!(r.reasons.len(), 2);
    assert!(!r.accounts[0].meta.is_signer);
    assert_eq!(r.accounts[0].role.as_ref().unwrap().signer, Some(true));
    assert!(encode_checked(&s, &s, "go", &json!({}), &bad).is_err());
    let a = [
        account(),
        AccountMeta {
            is_writable: true,
            ..account()
        },
        account(),
    ];
    assert_eq!(replay(&s, &a).status, Partial);
    s.instructions[0].remaining = Some(true);
    let r = replay(&s, &a);
    assert_eq!(r.status, Decoded);
    assert!(r.accounts[2].role.is_none());
    s.format = aomi_idl::SchemaFormat::Anchor;
    assert_eq!(
        replay(
            &s,
            &[
                account(),
                AccountMeta {
                    pubkey: "p".into(),
                    ..account()
                }
            ]
        )
        .status,
        Decoded
    );
}

#[test]
fn wrapper_offsets_and_depth_are_bounded() {
    let mut outer = schema(
        json!({"name":"forward","prefix":[1],"args":[],"accounts":[],"remaining":true,
        "wrapper":{"inner_program_id":"p","account_offset":1,"data_offset":1}}),
    );
    let mut leaf = empty();
    leaf.instructions[0].prefix = vec![2];
    outer.instructions.extend(leaf.instructions);
    let r = replay_candidate(&outer, &[account(), account()], &[1, 1, 2]);
    assert_eq!(r.status, Decoded);
    let inner = r.inner.unwrap();
    assert_eq!(inner.accounts.len(), 1);
    assert_eq!(inner.inner.unwrap().status, Decoded);
    assert_eq!(replay_candidate(&outer, &[], &[1, 2]).status, Partial);
    assert_eq!(replay_candidate(&outer, &[account()], &[1]).status, Partial);
    outer.instructions[0]
        .wrapper
        .as_mut()
        .unwrap()
        .account_offset = 0;
    let mut r = replay_candidate(&outer, &[], &[1; 12]);
    for _ in 0..8 {
        r = *r.inner.unwrap();
    }
    assert_eq!(r.status, Partial);
    assert_eq!(r.data.len(), 4);
    outer.instructions[0].wrapper.as_mut().unwrap().data_offset = usize::MAX;
    assert_eq!(replay_candidate(&outer, &[], &[1, 2]).status, Partial);
}

#[test]
fn native_strings_use_u64_and_lengths_are_exact() {
    let mut s = schema(
        json!({"name":"go","prefix":[1],"accounts":[],"remaining":false,"data_len":10,
        "args":[{"name":"v","type":"string"}]}),
    );
    s.format = aomi_idl::SchemaFormat::Native;
    let data = encode_checked(&s, &s, "go", &json!({"v":"x"}), &[]).unwrap();
    assert_eq!(data, [1, 1, 0, 0, 0, 0, 0, 0, 0, b'x']);
    for bytes in [
        &data[..9],
        &[1, 255, 255, 255, 255, 255, 255, 255, 255],
        &[1, 1, 0, 0, 0, 0, 0, 0, 0, 255],
    ] {
        let r = replay_candidate(&s, &[], bytes);
        assert_eq!(r.status, Partial);
        assert_eq!(r.data, bytes);
    }
    assert!(encode_checked(&s, &s, "go", &json!({"v":"xx"}), &[]).is_err());
}

#[test]
fn invalid_nested_layouts_fail_even_on_empty_values() {
    for ty in [
        json!({"defined":"Loop"}),
        json!({"option":{"defined":"missing"}}),
        json!({"vec":"bogus"}),
        json!({"array":["u8",u64::MAX]}),
        json!({"option":"u8","vec":"u8"}),
    ] {
        let mut s = empty();
        s.types = vec![json!({"name":"Loop","type":{"defined":"Loop"}})];
        s.instructions[0].args = Some(vec![json!({"name":"v","type":ty})]);
        assert_eq!(replay_candidate(&s, &[], &[1, 0]).status, Partial);
        assert!(encode_checked(&s, &s, "go", &json!({"v":null}), &[]).is_err());
    }
}

#[test]
fn imported_shank_and_anchor_keep_dispatch_and_unknown_layouts() {
    let idl = Idl::from_json_slice(include_bytes!("fixtures/phoenix-v1.json")).unwrap();
    let mut s = ProgramSchema::from_idl(&idl).unwrap();
    let mut a = vec![
        AccountMeta {
            is_writable: true,
            ..account()
        };
        10
    ];
    a[3].is_signer = true;
    let mut data = vec![13];
    data.extend([0; 16]);
    let r = replay_candidate(&s, &a, &data);
    assert_eq!(r.status, Decoded);
    s.provenance = Provenance::Verified;
    s.deployment = Some("test".into());
    s.evidence_refs.push("fixture".into());
    assert_eq!(
        encode_checked(&s, &s, "DepositFunds", &r.args.unwrap(), &a).unwrap(),
        data
    );
    let idl = Idl::from_value(
        json!({"name":"x","address":"p","version":"1","instructions":[{"name":"go"}]}),
    )
    .unwrap();
    let s = ProgramSchema::from_idl(&idl).unwrap();
    let p = idl.instruction_discriminator("go").unwrap();
    assert_eq!(p.len(), 8);
    assert_eq!(replay_candidate(&s, &[], &p).status, Partial);
}

#[test]
fn hostile_collection_lengths_and_zero_sized_expansion_are_bounded() {
    let mut s = empty();
    let mut ty = json!({"kind":"struct","fields":[]});
    for _ in 0..5 {
        ty = json!({"array":[ty,16]});
    }
    for (ty, body) in [(ty, vec![0; 16]), (json!({"vec":"u8"}), vec![255; 4])] {
        s.instructions[0].args = Some(vec![json!({"name":"v","type":ty})]);
        let mut bytes = vec![1];
        bytes.extend(body);
        let r = replay_candidate(&s, &[], &bytes);
        assert_eq!(r.status, Partial);
        assert_eq!(r.data, bytes);
        assert!(r.args.is_none());
    }
}

#[test]
fn unknown_flags_and_duplicate_fields_cannot_encode() {
    let mut s = schema(
        json!({"name":"go","prefix":[1],"args":[],"accounts":[{"name":"payer"}],"remaining":false}),
    );
    assert_eq!(replay_candidate(&s, &[account()], &[1]).status, Partial);
    assert!(encode_checked(&s, &s, "go", &json!({}), &[account()]).is_err());
    s.instructions[0].accounts = Some(vec![]);
    s.instructions[0].args = Some(vec![json!({"name":"x","type":"u8"}); 2]);
    assert!(encode_checked(&s, &s, "go", &json!({"x":1}), &[]).is_err());
    assert_eq!(replay_candidate(&s, &[], &[1, 1, 1]).status, Partial);
    s.instructions[0].prefix.clear();
    assert_eq!(replay_candidate(&s, &[], &[]).status, Undecoded);
}
