use aomi_idl::{
    AccountMeta, DecodeStatus::*, Framework, Idl, ProgramSchema, SchemaFormat, WrapperLayout,
    decode_instruction,
};
use serde_json::{Value, json};

fn schema(ix: Value) -> ProgramSchema {
    serde_json::from_value(json!({"program_id": "p", "format": "prefix", "instructions": [ix]}))
        .unwrap()
}

fn empty() -> ProgramSchema {
    schema(json!({"name": "go", "prefix": [1], "args": [], "accounts": [], "remaining": false}))
}

fn acct() -> AccountMeta {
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
fn anchor_and_shank_fixtures_normalize_decode_and_encode() {
    // Anchor <0.30 (Kamino nested account groups) + >=0.30 (Marinade).
    let mut kamino_idl = Idl::from_json_slice(include_bytes!("fixtures/kamino.json")).unwrap();
    let lending = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";
    kamino_idl.address = Some(lending.into());
    let mut kamino = ProgramSchema::from_idl(&kamino_idl).unwrap();
    kamino.instructions[0].remaining = Some(true);

    let mut marinade = ProgramSchema::from_idl(
        &Idl::from_json_slice(include_bytes!("fixtures/marinade.json")).unwrap(),
    )
    .unwrap();
    marinade.instructions[0].remaining = Some(true);

    let mut metas = numbered_accounts(12);
    for m in &mut metas {
        m.is_writable = true;
    }
    metas[6].is_signer = true;

    let schemas = [kamino, marinade];
    let refresh = decode_instruction(
        &schemas,
        lending,
        &metas,
        &[140, 144, 253, 21, 10, 74, 248, 3, 1],
    );
    assert_eq!(
        (refresh.status, refresh.name.as_deref(), refresh.args),
        (
            Decoded,
            Some("refreshObligationFarmsForReserve"),
            Some(json!({"mode": 1}))
        )
    );
    assert_eq!(
        refresh.accounts[4].role.as_ref().unwrap().name,
        "reserveFarmState"
    );
    assert!(refresh.accounts[10].role.is_none());

    let deposit = decode_instruction(
        &schemas,
        "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
        &metas,
        &[
            242, 35, 198, 137, 82, 225, 242, 182, 0, 202, 154, 59, 0, 0, 0, 0,
        ],
    );
    assert_eq!(
        (deposit.status, deposit.args),
        (Decoded, Some(json!({"lamports": 1_000_000_000})))
    );
    let transfer = deposit.accounts[6].role.as_ref().unwrap();
    assert_eq!(
        (transfer.name.as_str(), transfer.signer, transfer.writable),
        ("transfer_from", Some(true), Some(true))
    );

    // Shank (Phoenix + Sanctum): 1-byte discriminants (including 0) + round-trip encode.
    let phoenix_idl = Idl::from_json_slice(include_bytes!("fixtures/phoenix-v1.json")).unwrap();
    assert_eq!(
        (
            phoenix_idl.framework,
            phoenix_idl.instruction_discriminator("DepositFunds")
        ),
        (Framework::Shank, Some(vec![13]))
    );
    let phoenix = ProgramSchema::from_idl(&phoenix_idl).unwrap();
    let sanctum = ProgramSchema::from_idl(
        &Idl::from_json_slice(include_bytes!("fixtures/sanctum.json")).unwrap(),
    )
    .unwrap();

    let mut p_metas = vec![
        AccountMeta {
            is_writable: true,
            ..acct()
        };
        10
    ];
    p_metas[3].is_signer = true;
    let data = [13, 42, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0];
    let ix = phoenix.decode_instruction(&p_metas, &data);
    assert_eq!(
        (ix.status, ix.name.as_deref()),
        (Decoded, Some("DepositFunds"))
    );
    assert_eq!(
        ix.args,
        Some(json!({"depositFundsParams": {"quoteLotsToDeposit": 42, "baseLotsToDeposit": 7}}))
    );
    assert_eq!(
        phoenix
            .encode_instruction("DepositFunds", ix.args.as_ref().unwrap(), &p_metas)
            .unwrap(),
        data
    );

    let extra = phoenix.decode_instruction(&p_metas, &[&data[..], &[1]].concat());
    assert_eq!(extra.status, Partial);
    assert_eq!(extra.reasons, ["1 trailing bytes"]);

    // Zero discriminant + missing accounts surfaces Partial while preserving args.
    let sync = sanctum.decode_instruction(&[], &[0, 2, 1, 0, 0]);
    assert_eq!(
        (sync.status, sync.args),
        (Partial, Some(json!({"lst_index": 258})))
    );

    // Shank u16 overflow rejected; incomplete Anchor IDL stays Partial.
    assert!(Idl::from_value(json!({"name": "t", "version": "1", "address": "p", "instructions": [{"name": "w", "discriminant": {"type": "u16", "value": 65536}}]})).is_err());
    let inc = Idl::from_value(
        json!({"name": "x", "address": "p", "version": "1", "instructions": [{"name": "go"}]}),
    )
    .unwrap();
    assert_eq!(
        ProgramSchema::from_idl(&inc)
            .unwrap()
            .decode_instruction(&[], &inc.instruction_discriminator("go").unwrap())
            .status,
        Partial
    );
}

#[test]
fn wrapper_forwarding_bounds_depth_and_long_prefix_precedence() {
    let flight = "F1ightu9cujFYo34k9CabifLrJT8qzfDVM2Q7BqhJn2W";
    let phoenix = "EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih";
    let stop = hex::decode(
        "189a38686a082307ec2ea442eb5ca289e803000000000000e7030000000000000000000000000000010100",
    )
    .unwrap();
    let limit = hex::decode("189a38686a0823076cb021ba92e501c50100e8030000000000006400000000000000000000000000000000000000000000000000000000").unwrap();
    let args = json!([
        {"name": "triggerPrice", "type": "u64"}, {"name": "executionPrice", "type": "u64"},
        {"name": "tradeSize", "type": "u64"}, {"name": "tradeSide", "type": "u8"},
        {"name": "executionDirection", "type": "u8"}, {"name": "orderKind", "type": "u8"}
    ]);

    let mut outer = ProgramSchema::from_idl(&Idl::from_value(json!({
        "name": "flight", "version": "1", "address": flight,
        "instructions": [{"name": "proxy", "discriminator": [24, 154, 56, 104, 106, 8, 35, 7], "accounts": [], "args": []}]
    })).unwrap()).unwrap();
    outer.instructions[0].remaining = Some(true);
    outer.instructions[0].wrapper = Some(WrapperLayout {
        inner_program_id: phoenix.into(),
        account_offset: 6,
        data_offset: None,
    });

    let mut inner = ProgramSchema::from_idl(&Idl::from_value(json!({
        "name": "phoenix", "version": "1", "address": phoenix,
        "instructions": [{"name": "PlaceStopLoss", "discriminator": [236, 46, 164, 66, 235, 92, 162, 137], "args": args, "accounts": [{"name": "programAddress"}]}]
    })).unwrap()).unwrap();
    inner.instructions[0].remaining = Some(true);

    let metas = numbered_accounts(9);
    let proxy = decode_instruction(&[outer.clone(), inner], flight, &metas, &stop);
    assert_eq!(proxy.status, Decoded);
    let ix = proxy.inner.unwrap();
    assert_eq!(
        (ix.status, ix.name.as_deref(), &ix.accounts[0].meta),
        (Decoded, Some("PlaceStopLoss"), &metas[6])
    );
    assert_eq!(ix.args.as_ref().unwrap()["triggerPrice"], 1000);

    // Out-of-bounds account_offset fails as Partial; unmatched inner stays Undecoded.
    assert_eq!(
        decode_instruction(&[outer.clone()], flight, &metas[..2], &stop).status,
        Partial
    );
    assert_eq!(
        decode_instruction(&[outer.clone()], flight, &metas, &limit)
            .inner
            .unwrap()
            .status,
        Undecoded
    );

    // 16-byte flat prefix wins over 8-byte proxy prefix.
    let mut flat = ProgramSchema::from_idl(&Idl::from_value(json!({
        "name": "flight", "version": "1", "address": flight,
        "instructions": [{"name": "FlightPlaceStopLoss", "discriminator": stop[..16].to_vec(), "accounts": [], "args": args}]
    })).unwrap()).unwrap();
    flat.instructions[0].remaining = Some(true);
    assert_eq!(
        decode_instruction(&[flat, outer], flight, &metas, &stop)
            .name
            .as_deref(),
        Some("FlightPlaceStopLoss")
    );

    // Depth cap (8) and explicit data_offset validation.
    let mut rec = schema(json!({
        "name": "fwd", "prefix": [1], "args": [], "accounts": [], "remaining": true,
        "wrapper": {"inner_program_id": "p", "account_offset": 0, "data_offset": 1}
    }));
    let mut r = rec.decode_instruction(&[], &[1; 12]);
    for _ in 0..8 {
        r = *r.inner.unwrap();
    }
    assert_eq!((r.status, r.data.len()), (Partial, 4));
    rec.instructions[0].wrapper.as_mut().unwrap().data_offset = Some(usize::MAX);
    assert_eq!(rec.decode_instruction(&[], &[1, 2]).status, Partial);
}

#[test]
fn prefix_ambiguity_shadowing_accounts_and_native_encoding() {
    // Longest prefix wins; ties -> Ambiguous; shadowing blocks encode.
    let mut long = empty();
    long.instructions[0].prefix = vec![1; 20];
    long.instructions[0].name = "long".into();
    let mut short = empty();
    short.instructions[0].args = Some(vec![json!({"name": "tail", "type": {"array": ["u8", 19]}})]);
    assert_eq!(
        decode_instruction(&[short.clone(), long.clone()], "p", &[], &[1; 20])
            .name
            .as_deref(),
        Some("long")
    );
    assert_eq!(
        decode_instruction(&[long.clone(), long.clone()], "p", &[], &[1; 20]).status,
        Ambiguous
    );
    assert_eq!(
        decode_instruction(&[long.clone()], "other", &[], &[1; 20]).status,
        Undecoded
    );
    short.instructions.extend(long.instructions);
    assert!(
        short
            .encode_instruction("go", &json!({"tail": vec![1; 19]}), &[])
            .is_err()
    );

    // Account slots, privileges, remaining policy, and Anchor optional program-id placeholder.
    let mut s = schema(json!({
        "name": "go", "prefix": [1], "args": [], "remaining": false,
        "accounts": [
            {"name": "payer", "signer": true, "writable": false},
            {"name": "maybe", "optional": true, "signer": false, "writable": true}
        ]
    }));
    assert_eq!(s.decode_instruction(&[], &[1]).status, Partial);
    assert_eq!(s.decode_instruction(&[acct()], &[1]).status, Decoded);
    let bad = [
        AccountMeta {
            is_signer: false,
            ..acct()
        },
        acct(),
    ];
    assert_eq!(
        (
            s.decode_instruction(&bad, &[1]).status,
            s.decode_instruction(&bad, &[1]).reasons.len()
        ),
        (Partial, 2)
    );
    assert!(s.encode_instruction("go", &json!({}), &bad).is_err());

    let extra = [
        acct(),
        AccountMeta {
            is_writable: true,
            ..acct()
        },
        acct(),
    ];
    assert_eq!(s.decode_instruction(&extra, &[1]).status, Partial);
    s.instructions[0].remaining = Some(true);
    assert_eq!(s.decode_instruction(&extra, &[1]).status, Decoded);
    s.format = SchemaFormat::Anchor;
    assert_eq!(
        s.decode_instruction(
            &[
                acct(),
                AccountMeta {
                    pubkey: "p".into(),
                    ..acct()
                }
            ],
            &[1]
        )
        .status,
        Decoded
    );

    // Native u64-prefixed strings + exact data_len.
    let mut nat = schema(
        json!({"name": "go", "prefix": [1], "accounts": [], "remaining": false, "data_len": 10, "args": [{"name": "v", "type": "string"}]}),
    );
    nat.format = SchemaFormat::Native;
    let bytes = nat
        .encode_instruction("go", &json!({"v": "x"}), &[])
        .unwrap();
    assert_eq!(bytes, [1, 1, 0, 0, 0, 0, 0, 0, 0, b'x']);
    assert_eq!(nat.decode_instruction(&[], &bytes[..9]).status, Partial);
    assert!(
        nat.encode_instruction("go", &json!({"v": "xx"}), &[])
            .is_err()
    );
    assert!(
        nat.encode_instruction("go", &json!({"v": "x", "extra": 1}), &[])
            .is_err()
    );
}

#[test]
fn invalid_cyclic_and_hostile_layouts_fail_closed() {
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

    // Zero-sized nested array expansion and huge vec length are bounded.
    let mut zst = json!({"kind": "struct", "fields": []});
    for _ in 0..5 {
        zst = json!({"array": [zst, 16]});
    }
    for (ty, body) in [(zst, vec![0; 16]), (json!({"vec": "u8"}), vec![255; 4])] {
        let mut s = empty();
        s.instructions[0].args = Some(vec![json!({"name": "v", "type": ty})]);
        let raw = [&[1u8][..], &body].concat();
        let r = s.decode_instruction(&[], &raw);
        assert_eq!((r.status, r.args), (Partial, None));
    }

    // Unknown account flags, duplicate fields, and empty prefix fail closed.
    let mut s = schema(
        json!({"name": "go", "prefix": [1], "args": [], "accounts": [{"name": "payer"}], "remaining": false}),
    );
    assert!(s.encode_instruction("go", &json!({}), &[acct()]).is_err());
    s.instructions[0].accounts = Some(vec![]);
    s.instructions[0].args = Some(vec![json!({"name": "x", "type": "u8"}); 2]);
    assert!(s.encode_instruction("go", &json!({"x": 1}), &[]).is_err());
    s.instructions[0].prefix.clear();
    assert_eq!(s.decode_instruction(&[], &[]).status, Undecoded);
}

#[test]
fn nested_option_does_not_collapse_some_none_to_none() {
    let mut s = empty();
    s.instructions[0].args = Some(vec![json!({"name":"x","type":{"option":{"option":"u8"}}})]);
    let lost = s.decode_instruction(&[], &[1, 1, 0]);
    assert_eq!((lost.status, lost.args), (Partial, None));
    for raw in [&[1, 0][..], &[1, 1, 1, 7]] {
        let decoded = s.decode_instruction(&[], raw);
        assert_eq!(decoded.status, Decoded);
        assert_eq!(
            s.encode_instruction("go", &decoded.args.unwrap(), &[])
                .unwrap(),
            raw
        );
    }
}

#[test]
fn legacy_encoders_reject_empty_tags_cycles_and_oversized_arrays() {
    assert!(
        Idl::from_value(
            json!({"name":"n","version":"1","framework":"native","instructions":[
                {"name":"go","native_discriminator":[],"discriminator":[1]}
            ]})
        )
        .is_err()
    );
    let idl = Idl::from_value(json!({"name":"demo","version":"1","types":[
        {"name":"Loop","type":{"defined":"Loop"}},
        {"name":"Padded","serialization":"bytemuck","type":{"kind":"struct","fields":[]}}
    ], "instructions":[{"name":"go","args":[{"name":"x","type":{"defined":"Loop"}}]}]}))
    .unwrap();
    assert!(aomi_idl::encode_instruction(&idl, "go", &json!({"x":{}})).is_err());
    for ty in [
        json!({"defined":"Padded"}),
        json!({"kind":"struct","fields":[],"serialization":"bytemuck"}),
        json!({"kind":"struct","fields":[],"repr":{"kind":"c"}}),
    ] {
        assert!(aomi_idl::encode_value(&idl, &mut vec![], &ty, &json!({}), "x").is_err());
    }
    assert!(
        aomi_idl::encode_value(
            &idl,
            &mut vec![],
            &json!({"kind":"struct","fields":[]}),
            &json!({}),
            "x"
        )
        .is_ok()
    );
    for ty in [
        json!({"defined":"Loop"}),
        json!({"array":["u8",4294967296u64]}),
    ] {
        assert!(aomi_idl::encode_value(&idl, &mut vec![], &ty, &json!([]), "x").is_err());
    }
}

#[test]
fn only_anchor_defaults_missing_privileges_to_false() {
    for framework in ["native", "shank", "anchor"] {
        let idl = Idl::from_value(json!({"name":"n","version":"1","address":"p","framework":framework,
            "instructions":[{"name":"go","discriminator":[1],"args":[],"accounts":[{"name":"payer"}]}]})).unwrap();
        let s = ProgramSchema::from_idl(&idl).unwrap();
        let expected = if framework == "anchor" {
            Decoded
        } else {
            Partial
        };
        assert_eq!(s.decode_instruction(&[acct()], &[1]).status, expected);
    }
}

#[test]
fn meteora_transfer_hook_tuple_variant_round_trips() {
    let mut s = empty();
    s.instructions[0].args = Some(vec![
        json!({"name":"kind", "type":{"kind":"enum","variants":[
            {"name":"TransferHookX"},{"name":"TransferHookY"},{"name":"TransferHookReward"},
            {"name":"TransferHookMultiReward","fields":["u8"]},{"name":"TransferHookReferral"}
        ]}}),
    ]);
    let args = json!({"kind":{"variant":"TransferHookMultiReward","fields":[7]}});
    let raw = s.encode_instruction("go", &args, &[]).unwrap();
    assert_eq!(raw, [1, 3, 7]);
    assert_eq!(s.decode_instruction(&[], &raw).args, Some(args));
    assert_eq!(s.decode_instruction(&[], &raw[..2]).status, Partial);
    assert!(
        s.encode_instruction(
            "go",
            &json!({"kind":{"variant":"TransferHookMultiReward","fields":[]}}),
            &[]
        )
        .is_err()
    );
}

#[test]
fn native_struct_fields_keep_bincode_framing() {
    let mut s = empty();
    s.format = SchemaFormat::Native;
    s.types = vec![json!({"name":"Terms","type":{"kind":"struct","fields":[
        {"name":"lamports","type":"u64"},{"name":"locked","type":"bool"},{"name":"label","type":"string"}
    ]}})];
    s.instructions[0].args = Some(vec![
        json!({"name":"terms","type":{"defined":{"name":"Terms"}}}),
    ]);
    let args = json!({"terms":{"lamports":7,"locked":true,"label":"abc"}});
    let raw = [
        &[1][..],
        &7u64.to_le_bytes(),
        &[1],
        &3u64.to_le_bytes(),
        b"abc",
    ]
    .concat();
    assert_eq!(s.encode_instruction("go", &args, &[]).unwrap(), raw);
    assert_eq!(s.decode_instruction(&[], &raw).args, Some(args));
    assert_eq!(s.decode_instruction(&[], &raw[..14]).status, Partial);
}

#[test]
fn empty_native_struct_requires_an_object() {
    let idl = Idl::from_value(json!({"name":"n","version":"1","framework":"native","instructions":[
        {"name":"go","native_discriminator":[1],"args":[{"name":"terms","type":{"kind":"struct","fields":[]}}]}
    ]})).unwrap();
    assert_eq!(
        aomi_idl::encode_instruction(&idl, "go", &json!({"terms":{}})).unwrap(),
        [1]
    );
    assert!(aomi_idl::encode_instruction(&idl, "go", &json!({"terms":7})).is_err());
}

#[test]
fn replay_accepts_canonical_decimal_integers_at_any_depth() {
    let mut s = empty();
    s.types = vec![json!({"name":"Action","type":{"kind":"enum","variants":[
        {"name":"Named","fields":[{"name":"cap","type":"u64"},{"name":"delta","type":"i64"}]},
        {"name":"Tuple","fields":["u64",{"option":"i64"}]}
    ]}})];
    s.instructions[0].args = Some(vec![
        json!({"name":"actions","type":{"vec":{"defined":"Action"}}}),
        json!({"name":"range","type":{"array":["i64",2]}}),
        json!({"name":"memo","type":"string"}),
    ]);
    let args = json!({
        "actions":[
            {"variant":"Named","fields":{"cap":u64::MAX.to_string(),"delta":i64::MIN.to_string()}},
            {"variant":"Tuple","fields":["9007199254740993","-1"]}
        ],
        "range":[0,i64::MAX.to_string()], "memo":"001"
    });
    let bytes = s.encode_instruction("go", &args, &[]).unwrap();
    assert_eq!(
        s.decode_instruction(&[], &bytes).args.unwrap()["actions"][1]["fields"],
        json!([9007199254740993u64, -1])
    );
    for bad in ["01", "+1", "-0", " 1"] {
        let mut wrong = args.clone();
        wrong["range"][0] = json!(bad);
        assert!(s.encode_instruction("go", &wrong, &[]).is_err(), "{bad}");
    }
    let mut extra = args.clone();
    extra["actions"][0]["fields"]["extra"] = json!(1);
    assert!(s.encode_instruction("go", &extra, &[]).is_err());
}

#[test]
fn replay_keeps_other_integer_widths_strict() {
    let mut s = empty();
    for ty in ["u8", "i8", "u16", "i16", "u32", "i32", "u128", "i128"] {
        let (valid, invalid) = if ty.ends_with("128") {
            (json!("1"), json!(1))
        } else {
            (json!(1), json!("1"))
        };
        for format in [SchemaFormat::Native, SchemaFormat::Prefix] {
            s.format = format;
            let field = if format == SchemaFormat::Native {
                json!(ty)
            } else {
                json!({"option":ty})
            };
            s.instructions[0].args = Some(vec![json!({"name":"n","type":field})]);
            s.encode_instruction("go", &json!({"n":valid}), &[])
                .unwrap();
            assert!(
                s.encode_instruction("go", &json!({"n":invalid}), &[])
                    .is_err(),
                "{ty}"
            );
        }
    }
}
