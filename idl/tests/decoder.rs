use aomi_idl::{AccountMeta, DecodeStatus, Decoder, Framework, Idl, Wrapper};
use serde_json::json;

fn accounts(n: usize) -> Vec<AccountMeta> {
    (0..n)
        .map(|i| AccountMeta {
            pubkey: bs58::encode([i as u8; 32]).into_string(),
            is_signer: i == 0,
            is_writable: i % 2 == 0,
        })
        .collect()
}

// Instruction excerpts from aomi-labs/packages@92a67a0, packages/{kamino/idl/lending,
// marinade/idl/staking}.json. Omit docs, PDA seeds and fixed addresses.
#[test]
fn anchor_versions_share_account_positions_and_preserve_message_privileges() {
    let mut kamino = Idl::from_json_slice(include_bytes!("fixtures/kamino.json")).unwrap();
    let lending = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";
    kamino.address = Some(lending.into());
    let marinade = Idl::from_json_slice(include_bytes!("fixtures/marinade.json")).unwrap();
    let decoder = Decoder {
        idls: &[kamino, marinade],
        wrappers: &[],
    };
    let metas = accounts(12);
    let refresh =
        decoder.decode_instruction(lending, &metas, &[140, 144, 253, 21, 10, 74, 248, 3, 1]);
    assert_eq!(
        refresh.name.as_deref(),
        Some("refreshObligationFarmsForReserve")
    );
    assert_eq!(refresh.args, Some(json!({"mode":1})));
    let crank = &refresh.accounts[0];
    assert!(crank.meta.is_writable);
    let role = crank.role.as_ref().unwrap();
    assert!(role.signer && !role.writable);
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

    let deposit = decoder.decode_instruction(
        "MarBmsSgKXdrN1egZf5sqe1TMai9K1rChYNDJgjq7aD",
        &metas,
        &[
            242, 35, 198, 137, 82, 225, 242, 182, 0, 202, 154, 59, 0, 0, 0, 0,
        ],
    );
    assert_eq!(deposit.status, DecodeStatus::Decoded);
    assert_eq!(deposit.args, Some(json!({"lamports":1_000_000_000})));
    let transfer = deposit.accounts[6].role.as_ref().unwrap();
    assert_eq!(transfer.name, "transfer_from");
    assert!(transfer.signer && transfer.writable);
}

// Ellipsis-Labs/phoenix-v1@6ae54af, idl/phoenix_v1.json and aomi-labs/product-mono
// @70214fd, chain-data/svm/interfaces/sanctum/sanctum-s-controller-infinity.json.
#[test]
fn shank_recognizes_zero_and_resolves_named_argument_types() {
    let phoenix = Idl::from_json_slice(include_bytes!("fixtures/phoenix-v1.json")).unwrap();
    assert_eq!(phoenix.framework, Framework::Shank);
    assert_eq!(
        phoenix.instruction_discriminator("DepositFunds"),
        Some(vec![13])
    );
    let sanctum = Idl::from_json_slice(include_bytes!("fixtures/sanctum.json")).unwrap();
    let decoder = Decoder {
        idls: &[phoenix, sanctum],
        wrappers: &[],
    };
    let data = [13, 42, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0];
    let ix = decoder.decode_instruction(
        "PhoeNiXZ8ByJGLkxNfZRnkUfjvmuYqLR89jjFHGqdXY",
        &accounts(10),
        &data,
    );
    assert_eq!(ix.name.as_deref(), Some("DepositFunds"));
    assert_eq!(
        ix.args,
        Some(json!({"depositFundsParams":{"quoteLotsToDeposit":42,"baseLotsToDeposit":7}}))
    );
    assert!(ix.accounts[2].role.as_ref().unwrap().writable);
    assert!(ix.accounts[3].role.as_ref().unwrap().signer);
    let sync = decoder.decode_instruction(
        "5ocnV1qiCgaQR8Jb8xWnVbApfaygJ8tNoZfgPwsgx9kx",
        &[],
        &[0, 2, 1, 0, 0],
    );
    assert_eq!(sync.args, Some(json!({"lst_index":258})));
}

#[test]
fn unknown_program_tag_and_incomplete_body_keep_raw_input() {
    let phoenix = Idl::from_json_slice(include_bytes!("fixtures/phoenix-v1.json")).unwrap();
    let program = phoenix.address.clone().unwrap();
    let decoder = Decoder {
        idls: &[phoenix],
        wrappers: &[],
    };
    let metas = accounts(1);
    for (id, bytes, name) in [
        ("other", &[13; 17][..], None),
        (program.as_str(), &[99, 1], None),
        (&program, &[13], Some("DepositFunds")),
        (&program, &[13; 18], Some("DepositFunds")),
    ] {
        let ix = decoder.decode_instruction(id, &metas, bytes);
        assert_eq!(ix.program_id, id);
        assert_eq!(ix.status, DecodeStatus::Undecoded);
        assert_eq!(ix.data, bytes);
        assert_eq!(ix.accounts[0].meta, metas[0]);
        assert_eq!(ix.name.as_deref(), name);
        assert_eq!(ix.args, None);
    }
}

// Ellipsis-Labs/rise-public@010a31f, instructions.json, FlightPlaceStopLoss and
// ProxyInstruction. Layouts follow rust/ix/src/flight/proxy_instruction.rs and
// ts/src/core/ixBuilders/PlaceStopLoss/codec.ts (enum tags shown as u8).
#[test]
fn flight_forwards_inner_data_and_accounts_and_supports_flat_long_prefixes() {
    let flight = "F1ightu9cujFYo34k9CabifLrJT8qzfDVM2Q7BqhJn2W";
    let phoenix = "EtrnLzgbS7nMMy5fbD42kXiUzGg8XQzJ972Xtk1cjWih";
    let stop = hex::decode(
        "189a38686a082307ec2ea442eb5ca289e803000000000000e7030000000000000000000000000000010100",
    )
    .unwrap();
    let limit = hex::decode("189a38686a0823076cb021ba92e501c50100e8030000000000006400000000000000000000000000000000000000000000000000000000").unwrap();
    let args = json!([
        {"name":"triggerPrice","type":"u64"}, {"name":"executionPrice","type":"u64"},
        {"name":"tradeSize","type":"u64"}, {"name":"tradeSide","type":"u8"},
        {"name":"executionDirection","type":"u8"}, {"name":"orderKind","type":"u8"}
    ]);
    let outer = Idl::from_value(json!({
        "name":"flight","version":"1","address":flight,
        "instructions":[{"name":"proxy","discriminator":[24,154,56,104,106,8,35,7],"args":[]}]
    }))
    .unwrap();
    let inner = Idl::from_value(json!({
        "name":"phoenix","version":"1","address":phoenix,
        "instructions":[{"name":"PlaceStopLoss","discriminator":[236,46,164,66,235,92,162,137],
            "args":args, "accounts":[{"name":"programAddress"}]}]
    }))
    .unwrap();
    let metas = accounts(9);
    let decoder = Decoder {
        idls: &[outer.clone(), inner],
        wrappers: &[Wrapper {
            program_id: flight,
            instruction: "proxy",
            inner_program_id: phoenix,
            account_offset: 6,
        }],
    };
    let proxy = decoder.decode_instruction(flight, &metas, &stop);
    assert_eq!(proxy.status, DecodeStatus::Decoded);
    let ix = proxy.inner.unwrap();
    assert_eq!(ix.program_id, phoenix);
    assert_eq!(ix.name.as_deref(), Some("PlaceStopLoss"));
    assert_eq!(ix.accounts[0].meta, metas[6]);
    assert_eq!(ix.accounts[0].role.as_ref().unwrap().name, "programAddress");
    assert_eq!(ix.data, stop[8..]);
    assert_eq!(ix.args.as_ref().unwrap()["triggerPrice"], 1000);
    let unknown = decoder
        .decode_instruction(flight, &metas, &limit)
        .inner
        .unwrap();
    assert_eq!(unknown.status, DecodeStatus::Undecoded);
    assert_eq!(unknown.data, limit[8..]);

    let flat = Idl::from_value(json!({
        "name":"flight","version":"1","address":flight,"instructions":[
            {"name":"FlightPlaceStopLoss","discriminator":stop[..16].to_vec(),"args":args},
            {"name":"FlightLimit","discriminator":limit[..16].to_vec(),"args":[]}
        ]
    }))
    .unwrap();
    let decoder = Decoder {
        idls: &[flat, outer],
        wrappers: &[],
    };
    let flat_stop = decoder.decode_instruction(flight, &metas, &stop);
    assert_eq!(flat_stop.name.as_deref(), Some("FlightPlaceStopLoss"));
    assert_eq!(flat_stop.args, ix.args);
    let invalid = decoder.decode_instruction(flight, &metas, &limit);
    assert_eq!(invalid.name.as_deref(), Some("FlightLimit"));
    assert_eq!(invalid.status, DecodeStatus::Undecoded);
}

#[test]
fn shank_width_is_checked_and_duplicate_prefixes_are_ambiguous() {
    let parse = |value| {
        Idl::from_value(json!({
            "name":"tags","version":"1","address":"program","instructions":[
                {"name":"wide","discriminant":{"type":"u16","value":value}},
                {"name":"other","discriminator":[2,1]}
            ]
        }))
    };
    assert!(parse(65536).is_err());
    let idl = parse(258).unwrap();
    assert_eq!(idl.instruction_discriminator("wide"), Some(vec![2, 1]));
    let decoder = Decoder {
        idls: &[idl],
        wrappers: &[],
    };
    let ix = decoder.decode_instruction("program", &[], &[2, 1]);
    assert_eq!(ix.status, DecodeStatus::Undecoded);
    assert_eq!(ix.name, None);
}

#[test]
fn recursive_or_oversized_argument_layouts_do_not_abort_decoding() {
    let idl = Idl::from_value(json!({
        "name":"bad","version":"1","address":"program",
        "types":[{"name":"Loop","type":{"defined":"Loop"}}],
        "instructions":[
            {"name":"cycle","discriminator":[1],"args":[{"name":"v","type":{"defined":"Loop"}}]},
            {"name":"huge","discriminator":[2],"args":[{"name":"v","type":{"array":["u64",u64::MAX]}}]}
        ]
    })).unwrap();
    let decoder = Decoder {
        idls: &[idl],
        wrappers: &[],
    };
    for tag in [1, 2] {
        let ix = decoder.decode_instruction("program", &[], &[tag]);
        assert_eq!(ix.status, DecodeStatus::Undecoded);
        assert_eq!(ix.data, [tag]);
    }
}
