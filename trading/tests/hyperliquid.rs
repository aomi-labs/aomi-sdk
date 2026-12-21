use aomi_trading::{Action, Intent, Message, Network, Role, hyperliquid::*};
use serde_json::{Value, json};

const NOW: u64 = 1796800000000;

fn trade(action: Value) -> Trade {
    serde_json::from_value(action).unwrap()
}
fn order() -> Value {
    json!({"type":"order","orders":[{"a":5,"b":false,"p":"59.352","s":"0.17","r":false,"t":{"limit":{"tif":"Ioc"}}}],"grouping":"na"})
}
fn intent(operation: Operation) -> Intent {
    Intent {
        network: Network::Testnet,
        owner: format!("0x{}", "34".repeat(20)),
        binding: Some("generation".into()),
        action: Action::Hyperliquid(Request {
            nonce: NOW,
            operation,
        }),
    }
}

#[test]
fn python_signing_vectors() {
    for (action, nonce, expected) in [
        (
            order(),
            NOW,
            "d755e8c8fd84ca8b3d4dd34a9c9d637d2cbf6eeb728a75beefe469d8a065bdcb",
        ),
        (
            json!({"type":"cancel","cancels":[{"a":5,"o":123456789}]}),
            NOW + 1,
            "9a45ae384a7281be07f8fdfc6de87f14f2a1937e5f069713f0bcbb8f0732335f",
        ),
        (
            json!({"type":"updateLeverage","asset":5,"isCross":true,"leverage":3}),
            NOW + 2,
            "a16b0b153a8bb8eb5c782ab9e190c2b2784058c0529ecddca5463304e93d0732",
        ),
    ] {
        assert_eq!(
            trade(action).connection_id(nonce, None).unwrap(),
            format!("0x{expected}")
        );
    }
    let mut built = order();
    built["orders"][0]["c"] = json!(format!("0x{}", "12".repeat(16)));
    built["builder"] = json!({"b":format!("0x{}","45".repeat(20)),"f":10});
    for (action, expected) in [
        (
            built,
            "df95bbf40cee15d64bd7c7a85b267d5827aba57e1631fb4e6de38e68a2d89994",
        ),
        (
            json!({"type":"updateIsolatedMargin","asset":5,"isBuy":true,"ntli":-12345678}),
            "b529e24919095c9f33a3319f7899f2c677078f017817125b7f337061db822d8b",
        ),
    ] {
        assert_eq!(
            trade(action)
                .connection_id(NOW, Some(NOW + TTL_MS))
                .unwrap(),
            format!("0x{expected}")
        );
    }
}

#[test]
fn canonical_review_is_bound_to_price_generation_expiry_and_network() {
    let mut action = order();
    action["orders"][0]["c"] = json!(format!("0x{}", "12".repeat(16)));
    let request = intent(Operation::Trade {
        action: trade(action.clone()),
    });
    let review = request.review(NOW).unwrap();
    assert_eq!(review.role, Role::Trading);
    assert!(review.description.contains("59.352"));
    let mut state = json!(request);
    assert_eq!(
        Intent::parse(&state).unwrap().review(NOW).unwrap().message,
        review.message
    );
    for (path, value) in [
        ("/network", json!("mainnet")),
        ("/action/request/operation/action/orders/0/p", json!("1")),
        ("/action/request/nonce", json!(NOW + 1)),
    ] {
        let mut changed = state.clone();
        *changed.pointer_mut(path).unwrap() = value;
        assert_ne!(
            Intent::parse(&changed)
                .unwrap()
                .review(NOW)
                .unwrap()
                .message,
            review.message
        );
    }
    state["vaultAddress"] = json!(ZERO);
    assert!(Intent::parse(&state).is_err());
    assert!(request.review(NOW + TTL_MS).is_err());
    action["builder"] = json!({"b":format!("0x{}","45".repeat(20)),"f":1});
    assert!(
        intent(Operation::Trade {
            action: trade(action)
        })
        .review(NOW)
        .is_err()
    );
}

#[test]
fn approval_has_a_readable_utc_expiry_and_still_signs_milliseconds() {
    let request = intent(Operation::Approve {
        agent: format!("0x{}", "ab".repeat(20)),
        until: NOW + 3_600_000,
    });
    let approval = request.review(NOW).unwrap();
    assert!(approval.description.contains("09 Dec 2026 08:06:40 UTC"));
    let Message::Typed(data) = approval.message else {
        panic!()
    };
    assert_eq!(
        data["message"]["agentName"],
        "Aomi valid_until 1796803600000"
    );
}

#[test]
fn owner_only_withdrawal() {
    let mut request = intent(Operation::Withdraw {
        amount: "12".into(),
    });
    assert!(request.review(NOW).is_err());
    request.binding = None;
    let review = request.review(NOW).unwrap();
    let Message::Typed(data) = review.message else {
        panic!()
    };
    assert_eq!(review.role, Role::Owner);
    assert!(review.description.contains("owner on Arbitrum Sepolia"));
    assert!(review.description.contains("estimated fee 1 USDC"));
    assert_eq!(data["primaryType"], "HyperliquidTransaction:Withdraw");
    let Action::Hyperliquid(hl) = &request.action else {
        panic!()
    };
    let envelope = hl.envelope(&request).unwrap();
    assert_eq!(envelope["action"]["type"], "withdraw3");
    assert_eq!(envelope["action"]["destination"], request.owner);
    assert!(envelope.get("expiresAfter").is_none());
    request.network = Network::Mainnet;
    let main = request.review(NOW).unwrap().description;
    assert!(main.contains("owner on Arbitrum ·"));
    assert!(!main.contains("Sepolia"));
    request.owner.replace_range(2..3, "A");
    assert!(request.review(NOW).is_err());
}
