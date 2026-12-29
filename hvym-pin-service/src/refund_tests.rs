#![cfg(test)]

//! M-3: a publisher that cannot receive its refund must not block a slot.
//! M-4b: the duplicate-CID check is per publisher.
//!
//! The refund tests need a pay token whose transfer fails for one recipient,
//! which the built-in asset contract cannot do on demand, so a minimal token
//! with a block list is defined here (test only).

use crate::types::{EPOCH_LENGTH, NUM_SLOTS};
use crate::{PinServiceContract, PinServiceContractClient};
use soroban_sdk::{
    contract, contractimpl, contracttype,
    testutils::{Address as _, Ledger},
    Address, Env, String,
};

mod fussy_token {
    use super::*;

    #[contracttype]
    #[derive(Clone)]
    pub enum Key {
        Balance(Address),
        Blocked(Address),
    }

    #[contract]
    pub struct FussyToken;

    #[contractimpl]
    impl FussyToken {
        pub fn mint(e: Env, to: Address, amount: i128) {
            let key = Key::Balance(to);
            let bal: i128 = e.storage().persistent().get(&key).unwrap_or(0);
            e.storage().persistent().set(&key, &(bal + amount));
        }

        /// Make transfers to `who` fail (or work again).
        pub fn set_blocked(e: Env, who: Address, blocked: bool) {
            e.storage().persistent().set(&Key::Blocked(who), &blocked);
        }

        pub fn balance(e: Env, id: Address) -> i128 {
            e.storage().persistent().get(&Key::Balance(id)).unwrap_or(0)
        }

        pub fn transfer(e: Env, from: Address, to: Address, amount: i128) {
            from.require_auth();
            if e.storage()
                .persistent()
                .get(&Key::Blocked(to.clone()))
                .unwrap_or(false)
            {
                panic!("recipient cannot receive");
            }
            let from_key = Key::Balance(from);
            let from_bal: i128 = e.storage().persistent().get(&from_key).unwrap_or(0);
            if amount < 0 || from_bal < amount {
                panic!("insufficient balance");
            }
            e.storage().persistent().set(&from_key, &(from_bal - amount));
            let to_key = Key::Balance(to);
            let to_bal: i128 = e.storage().persistent().get(&to_key).unwrap_or(0);
            e.storage().persistent().set(&to_key, &(to_bal + amount));
        }
    }
}

use fussy_token::{FussyToken, FussyTokenClient};

const PIN_FEE: u32 = 100;
const JOIN_FEE: u32 = 50;
const MIN_PIN_QTY: u32 = 3;
const MIN_OFFER_PRICE: u32 = 10;
const PINNER_STAKE: u32 = 10_000;
const MAX_CYCLES: u32 = 60;
const FLAG_THRESHOLD: u32 = 3;
const ESCROW: i128 = (MIN_OFFER_PRICE * MIN_PIN_QTY) as i128;

struct Setup<'a> {
    env: Env,
    svc: PinServiceContractClient<'a>,
    token: FussyTokenClient<'a>,
    admin: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let token_addr = env.register(FussyToken, ());
    let token = FussyTokenClient::new(&env, &token_addr);
    let svc = PinServiceContractClient::new(
        &env,
        &env.register(
            PinServiceContract,
            (
                &admin,
                PIN_FEE,
                JOIN_FEE,
                MIN_PIN_QTY,
                MIN_OFFER_PRICE,
                PINNER_STAKE,
                &token_addr,
                MAX_CYCLES,
                FLAG_THRESHOLD,
            ),
        ),
    );
    Setup { env, svc, token, admin }
}

fn funded(s: &Setup) -> Address {
    let who = Address::generate(&s.env);
    s.token.mint(&who, &100_000);
    who
}

fn pin(s: &Setup, publisher: &Address, cid: &str) -> u32 {
    s.svc.create_pin(
        publisher,
        &String::from_str(&s.env, cid),
        &String::from_str(&s.env, "file.bin"),
        &String::from_str(&s.env, "https://gateway.test"),
        &MIN_OFFER_PRICE,
        &MIN_PIN_QTY,
    )
}

fn try_pin(s: &Setup, publisher: &Address, cid: &str) -> bool {
    s.svc
        .try_create_pin(
            publisher,
            &String::from_str(&s.env, cid),
            &String::from_str(&s.env, "file.bin"),
            &String::from_str(&s.env, "https://gateway.test"),
            &MIN_OFFER_PRICE,
            &MIN_PIN_QTY,
        )
        .is_ok()
}

fn expire_all(s: &Setup) {
    s.env.ledger().with_mut(|li| {
        li.sequence_number += MAX_CYCLES * EPOCH_LENGTH;
    });
}

// ---------------------------------------------------------------------------
// M-3
// ---------------------------------------------------------------------------

#[test]
fn m3_unrefundable_publisher_does_not_block_create_pin() {
    let s = setup();
    let bad = funded(&s);
    let other = funded(&s);
    assert_eq!(pin(&s, &bad, "QmBad"), 0);

    s.token.set_blocked(&bad, &true);
    expire_all(&s);

    // slot 0 is the lowest available slot; its cleanup must not trap
    assert!(try_pin(&s, &other, "QmOther"));
    assert_eq!(s.svc.get_slot(&0).publisher, other);
}

#[test]
fn m3_unrefundable_publisher_does_not_block_clear_expired_slot() {
    let s = setup();
    let bad = funded(&s);
    pin(&s, &bad, "QmBad");
    s.token.set_blocked(&bad, &true);
    expire_all(&s);

    assert!(s.svc.try_clear_expired_slot(&0).is_ok());
    assert_eq!(s.svc.get_all_slots().len(), 0);
}

#[test]
fn m3_unrefundable_publisher_does_not_block_force_clear_slot() {
    let s = setup();
    let bad = funded(&s);
    pin(&s, &bad, "QmBad");
    s.token.set_blocked(&bad, &true);

    assert!(s.svc.try_force_clear_slot(&s.admin, &0).is_ok());
    assert_eq!(s.svc.get_all_slots().len(), 0);
}

#[test]
fn m3_all_slots_poisoned_service_still_usable() {
    let s = setup();
    let bad = funded(&s);
    // one publisher holding every slot needs the per-publisher cap lifted
    s.svc.update_max_publisher_slots(&s.admin, &NUM_SLOTS);
    for i in 0..NUM_SLOTS {
        let cid = match i {
            0 => "Qm0", 1 => "Qm1", 2 => "Qm2", 3 => "Qm3", 4 => "Qm4",
            5 => "Qm5", 6 => "Qm6", 7 => "Qm7", 8 => "Qm8", _ => "Qm9",
        };
        pin(&s, &bad, cid);
    }
    s.token.set_blocked(&bad, &true);
    expire_all(&s);

    let other = funded(&s);
    assert!(try_pin(&s, &other, "QmA"));
    assert!(try_pin(&s, &other, "QmB"));
}

#[test]
fn m3_failed_refund_is_claimable_not_fees() {
    let s = setup();
    let bad = funded(&s);
    pin(&s, &bad, "QmBad");
    let paid_in = ESCROW + PIN_FEE as i128;
    assert_eq!(s.token.balance(&bad), 100_000 - paid_in);

    s.token.set_blocked(&bad, &true);
    expire_all(&s);
    s.svc.clear_expired_slot(&0);

    // the escrow is recorded for the publisher and is still in the contract
    assert_eq!(s.svc.refund_owed(&bad), ESCROW);
    assert_eq!(s.svc.fees_collected(), PIN_FEE as i128);
    assert_eq!(s.svc.balance(), paid_in);

    // withdrawing fees must leave the owed escrow behind
    s.svc.withdraw_fees(&s.admin, &s.admin);
    assert_eq!(s.svc.balance(), ESCROW);

    // while still blocked the claim fails and nothing is lost
    assert!(s.svc.try_claim_refund(&bad).is_err());
    assert_eq!(s.svc.refund_owed(&bad), ESCROW);

    s.token.set_blocked(&bad, &false);
    assert_eq!(s.svc.claim_refund(&bad), ESCROW);
    assert_eq!(s.token.balance(&bad), 100_000 - PIN_FEE as i128);
    assert_eq!(s.svc.refund_owed(&bad), 0);
    assert_eq!(s.svc.balance(), 0);

    // nothing to claim twice
    assert!(s.svc.try_claim_refund(&bad).is_err());
}

#[test]
fn m3_failed_refunds_accumulate_across_paths() {
    let s = setup();
    let bad = funded(&s);
    let other = funded(&s);
    pin(&s, &bad, "QmOne"); // slot 0, freed by another publisher's create_pin
    pin(&s, &bad, "QmTwo"); // slot 1, freed by the admin
    s.token.set_blocked(&bad, &true);

    s.svc.force_clear_slot(&s.admin, &1);
    assert_eq!(s.svc.refund_owed(&bad), ESCROW);

    expire_all(&s);
    pin(&s, &other, "QmOther");
    assert_eq!(s.svc.refund_owed(&bad), 2 * ESCROW);
}

#[test]
fn m3_working_refund_is_paid_directly() {
    let s = setup();
    let good = funded(&s);
    pin(&s, &good, "QmGood");
    expire_all(&s);
    s.svc.clear_expired_slot(&0);

    assert_eq!(s.token.balance(&good), 100_000 - PIN_FEE as i128);
    assert_eq!(s.svc.refund_owed(&good), 0);
    assert!(s.svc.try_claim_refund(&good).is_err());
}

#[test]
fn m3_claim_refund_needs_the_publishers_signature() {
    let s = setup();
    let bad = funded(&s);
    pin(&s, &bad, "QmBad");
    s.token.set_blocked(&bad, &true);
    s.svc.force_clear_slot(&s.admin, &0);
    s.token.set_blocked(&bad, &false);

    s.env.set_auths(&[]);
    assert!(s.svc.try_claim_refund(&bad).is_err());
    assert_eq!(s.svc.refund_owed(&bad), ESCROW);
}

// ---------------------------------------------------------------------------
// M-4b
// ---------------------------------------------------------------------------

#[test]
fn m4b_cid_squat_does_not_block_real_publisher() {
    let s = setup();
    let attacker = funded(&s);
    let victim = funded(&s);
    pin(&s, &attacker, "QmVictimsContent");
    assert!(try_pin(&s, &victim, "QmVictimsContent"));
    assert_eq!(s.svc.get_all_slots().len(), 2);
}

#[test]
fn m4b_same_publisher_still_cannot_duplicate_live_cid() {
    let s = setup();
    let publisher = funded(&s);
    pin(&s, &publisher, "QmSame");
    assert!(!try_pin(&s, &publisher, "QmSame"));

    // once the first slot is gone the publisher may pin the CID again
    s.svc.cancel_pin(&publisher, &0);
    assert!(try_pin(&s, &publisher, "QmSame"));
}
