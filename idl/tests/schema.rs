use aomi_idl::{
    AccountMeta, DecodeStatus::*, Framework, Idl, ProgramSchema, SchemaFormat, WrapperLayout,
    decode_instruction,
};
use serde_json::{Value, json};

fn schema(ix: Value) -> ProgramSchema {
    serde_json::from_value(json!({
        "program_id": "p",
        "format": "prefix",
        "instructions": [ix]
    }))
    .unwrap()
}

fn empty() -> ProgramSchema {
    schema(json!({"name": "go", "prefix": [1], "args": [], "accounts": [], "remaining": false}))
}

fn account() -> AccountMeta {
    AccountMeta {
        pubkey: "key".into(),
        is_signer: true,
        is_writable: false,
    }
}

fn numbered_accounts(n: usize) -> Vec<AccountMeta> {
    (0..n)
        .map(|i| AccountMeta {
            pubkey: bs58::encode([i as u8; 32]).into_string(),
            is_signer: i == 0,
            is_writable: i % 2 == 0,
        })
        .collect()
}

#[test]
fn anchor_kamino_and_marinade_normalize_to_program_schema() {
    let mut kamino_idl = Idl::from_json_slice(include_bytes!("fixtures/kamino.json")).unwrap();
    let lending = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";
    kamino_idl.address = Some(lending.into());
    let mut kamino = ProgramSchema::from_idl(&kamino_idl).unwrap();
    kamino.instructions[0].remaining = Some(true);

    let marinade_idl = Idl::from_json_slice(include_bytes!("fixtures/marinade.json")).unwrap();
    let mut marinade = ProgramSchema::from_idl(&marinade_idl).unwrap();
    marinade.instructions[0].remaining = Some(true);

    let schemas = [kamino, marinade];
    let mut metas = numbered_accounts(12);
    for m in &mut metas {
        m.is_writable = true;
    }
    metas[6].is_signer = true;

    let refresh = decode_instruction(
        &schemas,
        lending,
        &metas,
        &[140, 144, 253, 21, 10, 74, 248, 3, 1],
    );
    assert_eq!(refresh.status, Decoded);
    assert_eq!(
        refresh.name.as_deref(),
        Some("refreshObligationFarmsForReserve")
    );
    assert_eq!(refresh.args, Some(json!({"mode": 1})));
    assert!(refresh.accounts[0].meta.is_writable);
    let crank = refresh.accounts[0].role.as_ref().unwrap();
    assert_eq!((crank.signer, crank.writable), (Some(true), Some(false)));
    assert_eq!(
        refresh.accounts[4].role.as_ref().unwrap().name,
        "reserveFarmState"
    );
    assert_eq!(
        refresh.accounts[7].role.as_ref().unwrap().name,
        "farmsProgram"
    );
    assert_eq!(refresh.accounts[10].meta, metas[10]);
    assert!(refresh.accounts[10].role.is_none());

    let deposit = decode_instruction(
        &schemas,
        "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
        &metas,
        &[
            242, 35, 198, 137, 82, 225, 242, 182, 0, 202, 154, 59, 0, 0, 0, 0,
        ],
    );
    assert_eq!(deposit.status, Decoded);
    assert_eq!(deposit.args, Some(json!({"lamports": 1_000_000_000})));
    let transfer = deposit.accounts[6].role.as_ref().unwrap();
    assert_eq!(transfer.name, "transfer_from");
    assert_eq!(
        (transfer.signer, transfer.writable),
        (Some(true), Some(true))
    );
}

#[test]
fn shank_phoenix_and_sanctum_decode_and_encode_round_trip() {
    let phoenix_idl = Idl::from_json_slice(include_bytes!("fixtures/phoenix-v1.json")).unwrap();
    assert_eq!(phoenix_idl.framework, Framework::Shank);
    assert_eq!(
        phoenix_idl.instruction_discriminator("DepositFunds"),
        Some(vec![13])
    );
    let phoenix = ProgramSchema::from_idl(&phoenix_idl).unwrap();

    let sanctum_idl = Idl::from_json_slice(include_bytes!("fixtures/sanctum.json")).unwrap();
    let sanctum = ProgramSchema::from_idl(&sanctum_idl).unwrap();
    let schemas = [phoenix.clone(), sanctum];

    let mut metas = vec![
        AccountMeta {
            is_writable: true,
            ..account()
        };
        10
    ];
    metas[3].is_signer = true;
    let data = [13, 42, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0];
    let ix = decode_instruction(
        &schemas,
        "PhoeNiXZ8ByJGLkxNfZRnkUfjvmuYqLR89jjFHGqdXY",
        &metas,
        &data,
    );
    assert_eq!(ix.status, Decoded);
    assert_eq!(ix.name.as_deref(), Some("DepositFunds"));
    assert_eq!(
        ix.args,
        Some(json!({"depositFundsParams": {"quoteLotsToDeposit": 42, "baseLotsToDeposit": 7}}))
    );
    assert_eq!(ix.accounts[2].role.as_ref().unwrap().writable, Some(true));
    assert_eq!(ix.accounts[3].role.as_ref().unwrap().signer, Some(true));
    assert_eq!(
        phoenix
            .encode_instruction("DepositFunds", ix.args.as_ref().unwrap(), &metas)
            .unwrap(),
        data
    );

    // Zero discriminant + missing accounts properly surfaces Partial while preserving args.
    let sync = decode_instruction(
        &schemas,
        "5ocnV1qiCgaQR8Jb8xWnVbApfaygJ8tNoZfgPwsgx9kx",
        &[],
        &[0, 2, 1, 0, 0],
    );
    assert_eq!(sync.status, Partial);
    assert_eq!(sync.args, Some(json!({"lst_index": 258})));

    // Unknown program, unknown tag, truncated body, and trailing bytes retain raw input.
    let program = &phoenix.program_id;
    for (id, bytes, status, name) in [
        ("other", &[13; 17][..], Undecoded, None),
        (program.as_str(), &[99, 1], Undecoded, None),
        (program.as_str(), &[13], Partial, Some("DepositFunds")),
        (program.as_str(), &[13; 18], Partial, Some("DepositFunds")),
    ] {
        let r = decode_instruction(&schemas, id, &metas[..1], bytes);
        assert_eq!(r.program_id, id);
        assert_eq!(r.status, status);
        assert_eq!(r.data, bytes);
        assert_eq!(r.accounts[0].meta, metas[0]);
        assert_eq!(r.name.as_deref(), name);
    }

    // Shank discriminant range check and missing-args/accounts Anchor IDL -> Partial.
    assert!(
        Idl::from_value(json!({
            "name": "tags", "version": "1", "address": "p",
            "instructions": [{"name": "wide", "discriminant": {"type": "u16", "value": 65536}}]
        }))
        .is_err()
    );
    let incomplete = Idl::from_value(json!({
        "name": "x", "address": "p", "version": "1", "instructions": [{"name": "go"}]
    }))
    .unwrap();
    let s = ProgramSchema::from_idl(&incomplete).unwrap();
    let disc = incomplete.instruction_discriminator("go").unwrap();
    assert_eq!(disc.len(), 8);
    assert_eq!(s.decode_instruction(&[], &disc).status, Partial);
}

#[test]
fn rise_flight_wrapper_and_flat_long_prefixes() {
    let flight = "F1ightu9cujFYo34k9CabifLrJT8qzfDVM2Q7BqhJn2W";
    let phoenix = "EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih";
    let stop = hex::decode(
        "189a38686a082307ec2ea442eb5ca289e803000000000000e7030000000000000000000000000000010100",
    )
    .unwrap();
    let limit = hex::decode(
        "189a38686a0823076cb021ba92e501c50100e8030000000000006400000000000000000000000000000000000000000000000000000000",
    )
    .unwrap();
    let args = json!([
        {"name": "triggerPrice", "type": "u64"},
        {"name": "executionPrice", "type": "u64"},
        {"name": "tradeSize", "type": "u64"},
        {"name": "tradeSide", "type": "u8"},
        {"name": "executionDirection", "type": "u8"},
        {"name": "orderKind", "type": "u8"}
    ]);

    let outer_idl = Idl::from_value(json!({
        "name": "flight", "version": "1", "address": flight,
        "instructions": [{"name": "proxy", "discriminator": [24, 154, 56, 104, 106, 8, 35, 7], "accounts": [], "args": []}]
    }))
    .unwrap();
    let mut outer = ProgramSchema::from_idl(&outer_idl)
        .unwrap()
        .with_wrapper(
            "proxy",
            WrapperLayout {
                inner_program_id: phoenix.into(),
                account_offset: 6,
                data_offset: None,
            },
        )
        .unwrap();
    outer.instructions[0].remaining = Some(true);

    let inner_idl = Idl::from_value(json!({
        "name": "phoenix", "version": "1", "address": phoenix,
        "instructions": [{"name": "PlaceStopLoss", "discriminator": [236, 46, 164, 66, 235, 92, 162, 137],
            "args": args, "accounts": [{"name": "programAddress"}]}]
    }))
    .unwrap();
    let mut inner = ProgramSchema::from_idl(&inner_idl).unwrap();
    inner.instructions[0].remaining = Some(true);

    let metas = numbered_accounts(9);
    let proxy = decode_instruction(&[outer.clone(), inner], flight, &metas, &stop);
    assert_eq!(proxy.status, Decoded);
    let ix = proxy.inner.unwrap();
    assert_eq!(ix.status, Decoded);
    assert_eq!(ix.program_id, phoenix);
    assert_eq!(ix.name.as_deref(), Some("PlaceStopLoss"));
    assert_eq!(ix.accounts[0].meta, metas[6]);
    assert_eq!(ix.accounts[0].role.as_ref().unwrap().name, "programAddress");
    assert_eq!(ix.data, stop[8..]);
    assert_eq!(ix.args.as_ref().unwrap()["triggerPrice"], 1000);

    // Invalid account_offset is rejected as Partial rather than silently slicing to empty.
    let short_accts = decode_instruction(&[outer.clone()], flight, &metas[..2], &stop);
    assert_eq!(short_accts.status, Partial);
    assert!(short_accts.inner.is_none());

    // Unmatched inner retains raw forwarded bytes with status Undecoded.
    let unknown = decode_instruction(&[outer.clone()], flight, &metas, &limit)
        .inner
        .unwrap();
    assert_eq!(unknown.status, Undecoded);
    assert_eq!(unknown.data, limit[8..]);

    // Longer 16-byte flat prefix wins over 8-byte proxy prefix.
    let flat_idl = Idl::from_value(json!({
        "name": "flight", "version": "1", "address": flight,
        "instructions": [
            {"name": "FlightPlaceStopLoss", "discriminator": stop[..16].to_vec(), "accounts": [], "args": args},
            {"name": "FlightLimit", "discriminator": limit[..16].to_vec(), "accounts": [], "args": []}
        ]
    }))
    .unwrap();
    let mut flat = ProgramSchema::from_idl(&flat_idl).unwrap();
    for i in &mut flat.instructions {
        i.remaining = Some(true);
    }
    let flat_stop = decode_instruction(&[flat.clone(), outer.clone()], flight, &metas, &stop);
    assert_eq!(flat_stop.status, Decoded);
    assert_eq!(flat_stop.name.as_deref(), Some("FlightPlaceStopLoss"));
    assert_eq!(flat_stop.args, ix.args);
    let trailing = decode_instruction(&[flat, outer], flight, &metas, &limit);
    assert_eq!(trailing.name.as_deref(), Some("FlightLimit"));
    assert_eq!(trailing.status, Partial);
}

#[test]
fn incremental_schema_serialization_and_structural_encoding() {
    let mut s = schema(json!({"name": "go", "prefix": [1]}));
    let r = s.decode_instruction(&[], &[1]);
    assert_eq!(r.status, Partial);
    assert_eq!(r.args, None);
    assert_eq!(r.reasons.len(), 2);
    assert!(s.encode_instruction("go", &json!({}), &[]).is_err());

    s.instructions[0] = empty().instructions.remove(0);
    let restored: ProgramSchema = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
    let r = restored.decode_instruction(&[], &[1]);
    assert_eq!(r, s.decode_instruction(&[], &[1]));
    assert_eq!(r.status, Decoded);
    assert_eq!(r.args, Some(json!({})));
    assert_eq!(serde_json::to_value(&r).unwrap()["status"], "decoded");
    assert_eq!(
        restored.encode_instruction("go", &json!({}), &[]).unwrap(),
        [1]
    );

    // Extra unexpected JSON args or incomplete fields fail exact replay on encode.
    assert!(
        restored
            .encode_instruction("go", &json!({"extra": 1}), &[])
            .is_err()
    );
    for field in ["args", "accounts", "remaining"] {
        let mut value = serde_json::to_value(&restored).unwrap();
        value["instructions"][0][field] = Value::Null;
        let partial: ProgramSchema = serde_json::from_value(value).unwrap();
        assert!(partial.encode_instruction("go", &json!({}), &[]).is_err());
    }
}

#[test]
fn explicit_long_prefix_ties_and_shadowing() {
    let mut long = empty();
    long.instructions[0].prefix = vec![1; 20];
    long.instructions[0].name = "long".into();
    let mut short = empty();
    short.instructions[0].args = Some(vec![json!({"name": "tail", "type": {"array": ["u8", 19]}})]);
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
    assert!(
        short
            .encode_instruction("go", &json!({"tail": vec![1; 19]}), &[])
            .is_err()
    );
}

#[test]
fn account_slots_and_privileges_are_checked_independently() {
    let mut s = schema(json!({
        "name": "go", "prefix": [1], "args": [], "remaining": false,
        "accounts": [
            {"name": "payer", "signer": true, "writable": false},
            {"name": "maybe", "optional": true, "signer": false, "writable": true}
        ]
    }));
    assert_eq!(s.decode_instruction(&[], &[1]).status, Partial);
    assert_eq!(s.decode_instruction(&[account()], &[1]).status, Decoded);

    let bad = [
        AccountMeta {
            is_signer: false,
            ..account()
        },
        account(),
    ];
    let r = s.decode_instruction(&bad, &[1]);
    assert_eq!(r.status, Partial);
    assert_eq!(r.reasons.len(), 2);
    assert!(!r.accounts[0].meta.is_signer);
    assert_eq!(r.accounts[0].role.as_ref().unwrap().signer, Some(true));
    assert!(s.encode_instruction("go", &json!({}), &bad).is_err());

    let extra = [
        account(),
        AccountMeta {
            is_writable: true,
            ..account()
        },
        account(),
    ];
    assert_eq!(s.decode_instruction(&extra, &[1]).status, Partial);
    s.instructions[0].remaining = Some(true);
    let r = s.decode_instruction(&extra, &[1]);
    assert_eq!(r.status, Decoded);
    assert!(r.accounts[2].role.is_none());

    // Anchor encodes omitted optional slots by passing the program id.
    s.format = SchemaFormat::Anchor;
    assert_eq!(
        s.decode_instruction(
            &[
                account(),
                AccountMeta {
                    pubkey: "p".into(),
                    ..account()
                }
            ],
            &[1],
        )
        .status,
        Decoded
    );
}

#[test]
fn wrapper_offsets_and_depth_are_bounded() {
    let mut outer = schema(json!({
        "name": "forward", "prefix": [1], "args": [], "accounts": [], "remaining": true,
        "wrapper": {"inner_program_id": "p", "account_offset": 1, "data_offset": 1}
    }));
    let mut leaf = empty();
    leaf.instructions[0].prefix = vec![2];
    outer.instructions.extend(leaf.instructions);

    let r = outer.decode_instruction(&[account(), account()], &[1, 1, 2]);
    assert_eq!(r.status, Decoded);
    let inner = r.inner.unwrap();
    assert_eq!(inner.accounts.len(), 1);
    assert_eq!(inner.inner.unwrap().status, Decoded);
    assert_eq!(outer.decode_instruction(&[], &[1, 2]).status, Partial);
    assert_eq!(outer.decode_instruction(&[account()], &[1]).status, Partial);

    outer.instructions[0]
        .wrapper
        .as_mut()
        .unwrap()
        .account_offset = 0;
    let mut r = outer.decode_instruction(&[], &[1; 12]);
    for _ in 0..8 {
        r = *r.inner.unwrap();
    }
    assert_eq!(r.status, Partial);
    assert_eq!(r.data.len(), 4);

    outer.instructions[0].wrapper.as_mut().unwrap().data_offset = Some(usize::MAX);
    assert_eq!(outer.decode_instruction(&[], &[1, 2]).status, Partial);
}

#[test]
fn native_strings_use_u64_and_lengths_are_exact() {
    let mut s = schema(json!({
        "name": "go", "prefix": [1], "accounts": [], "remaining": false, "data_len": 10,
        "args": [{"name": "v", "type": "string"}]
    }));
    s.format = SchemaFormat::Native;
    let data = s.encode_instruction("go", &json!({"v": "x"}), &[]).unwrap();
    assert_eq!(data, [1, 1, 0, 0, 0, 0, 0, 0, 0, b'x']);
    for bytes in [
        &data[..9],
        &[1, 255, 255, 255, 255, 255, 255, 255, 255],
        &[1, 1, 0, 0, 0, 0, 0, 0, 0, 255],
    ] {
        let r = s.decode_instruction(&[], bytes);
        assert_eq!(r.status, Partial);
        assert_eq!(r.data, bytes);
    }
    assert!(
        s.encode_instruction("go", &json!({"v": "xx"}), &[])
            .is_err()
    );
}

#[test]
fn invalid_layouts_hostile_collections_and_duplicate_fields_fail_closed() {
    for ty in [
        json!({"defined": "Loop"}),
        json!({"option": {"defined": "missing"}}),
        json!({"vec": "bogus"}),
        json!({"array": ["u8", u64::MAX]}),
        json!({"option": "u8", "vec": "u8"}),
    ] {
        let mut s = empty();
        s.types = vec![json!({"name": "Loop", "type": {"defined": "Loop"}})];
        s.instructions[0].args = Some(vec![json!({"name": "v", "type": ty})]);
        assert_eq!(s.decode_instruction(&[], &[1, 0]).status, Partial);
        assert!(
            s.encode_instruction("go", &json!({"v": null}), &[])
                .is_err()
        );
    }

    // Hostile zero-sized array expansion and huge vec lengths are bounded.
    let mut s = empty();
    let mut ty = json!({"kind": "struct", "fields": []});
    for _ in 0..5 {
        ty = json!({"array": [ty, 16]});
    }
    for (ty, body) in [(ty, vec![0; 16]), (json!({"vec": "u8"}), vec![255; 4])] {
        s.instructions[0].args = Some(vec![json!({"name": "v", "type": ty})]);
        let mut bytes = vec![1];
        bytes.extend(body);
        let r = s.decode_instruction(&[], &bytes);
        assert_eq!(r.status, Partial);
        assert_eq!(r.data, bytes);
        assert!(r.args.is_none());
    }

    // Unknown account flags, duplicate argument fields, and empty prefixes fail closed.
    let mut s = schema(json!({
        "name": "go", "prefix": [1], "args": [], "accounts": [{"name": "payer"}], "remaining": false
    }));
    assert_eq!(s.decode_instruction(&[account()], &[1]).status, Partial);
    assert!(
        s.encode_instruction("go", &json!({}), &[account()])
            .is_err()
    );
    s.instructions[0].accounts = Some(vec![]);
    s.instructions[0].args = Some(vec![json!({"name": "x", "type": "u8"}); 2]);
    assert!(s.encode_instruction("go", &json!({"x": 1}), &[]).is_err());
    assert_eq!(s.decode_instruction(&[], &[1, 1, 1]).status, Partial);
    s.instructions[0].prefix.clear();
    assert_eq!(s.decode_instruction(&[], &[]).status, Undecoded);
}
