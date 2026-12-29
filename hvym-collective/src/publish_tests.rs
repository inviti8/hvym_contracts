#![cfg(test)]

//! M-6: file token identity is (caller, ipfs_hash) and the hash must look
//! like a CID. M-7: publish_file / publish_encrypted_share are for members,
//! the publisher is the authenticated caller, and the hash -> publisher
//! record cannot be overwritten by someone else.
//!
//! All of these run against the natively registered contract.

extern crate std;

use crate::{CollectiveContract, CollectiveContractClient, PublishEncryptedEvent, PublishFileEvent};
use soroban_sdk::testutils::{Address as _, Events, Ledger};
use soroban_sdk::{token, Address, Env, String, TryFromVal};

const JOIN_FEE: u32 = 10;
const MINT_FEE: u32 = 5;
const OPUS_REWARD: u32 = 100;
const OPUS_SPLIT: u32 = 10;
const PUBLISHER_REWARD: i128 = 90;

const CID_V0: &str = "QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG";
const CID_V0_B: &str = "QmT78zSuBmuS4z925WZfrqQ1qHaJ56DQaTfyMUF7F8ff5o";
const CID_V1: &str = "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi";

struct Setup<'a> {
    env: Env,
    collective: CollectiveContractClient<'a>,
    pay: token::Client<'a>,
    opus: token::Client<'a>,
    admin: Address,
}

/// A launched collective (opus token set) with mock_all_auths on.
fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);

    let pay_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let opus_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let collective = CollectiveContractClient::new(
        &env,
        &env.register(
            CollectiveContract,
            (&admin, JOIN_FEE, MINT_FEE, &pay_addr, OPUS_REWARD, OPUS_SPLIT),
        ),
    );
    token::StellarAssetClient::new(&env, &opus_addr).set_admin(&collective.address);
    collective.set_opus_token(&admin, &opus_addr, &0);

    Setup {
        pay: token::Client::new(&env, &pay_addr),
        opus: token::Client::new(&env, &opus_addr),
        env,
        collective,
        admin,
    }
}

fn funded(s: &Setup) -> Address {
    let who = Address::generate(&s.env);
    token::StellarAssetClient::new(&s.env, &s.pay.address).mint(&who, &1_000);
    who
}

fn member(s: &Setup) -> Address {
    let who = funded(s);
    s.collective.join(&who);
    who
}

fn st(s: &Setup, v: &str) -> String {
    String::from_str(&s.env, v)
}

fn try_deploy(s: &Setup, caller: &Address, cid: &str) -> Option<Address> {
    match s.collective.try_deploy_ipfs_token(
        caller,
        &st(s, "MyFile"),
        &st(s, cid),
        &st(s, "image/png"),
        &st(s, "https://ipfs.io"),
        &None,
    ) {
        Ok(Ok(addr)) => Some(addr),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// M-6
// ---------------------------------------------------------------------------

#[test]
fn m6_squatter_cannot_block_authors_token() {
    let s = setup();
    let squatter = member(&s);
    let author = member(&s);

    let squat = try_deploy(&s, &squatter, CID_V0).expect("first deploy works");
    let real = try_deploy(&s, &author, CID_V0).expect("the author can still deploy its own CID");
    assert_ne!(squat, real);
}

#[test]
fn m6_same_member_cannot_deploy_a_cid_twice() {
    let s = setup();
    let author = member(&s);
    assert!(try_deploy(&s, &author, CID_V0).is_some());
    assert!(try_deploy(&s, &author, CID_V0).is_none());
    // a different CID is a different token
    assert!(try_deploy(&s, &author, CID_V0_B).is_some());
}

#[test]
fn m6_accepts_cid_v0_and_v1() {
    let s = setup();
    let author = member(&s);
    assert!(try_deploy(&s, &author, CID_V0).is_some());
    assert!(try_deploy(&s, &author, CID_V1).is_some());
    // both deploy; the reward is paid once per period (see the farming tests)
    assert_eq!(s.opus.balance(&author), PUBLISHER_REWARD);
}

#[test]
fn m6_rejects_strings_that_are_not_cids() {
    let s = setup();
    let farmer = member(&s);
    let paid_before = s.pay.balance(&farmer);

    let junk = [
        "",
        "junk-1",
        "QmHash",
        // right length for a CIDv0, wrong prefix
        "XXYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG",
        // Qm prefix, one character short / one too many
        "QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbd",
        "QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdGG",
        // b prefix but too short for a CIDv1
        "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgt",
        // right shape, but not letters and digits
        "QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPb-G",
        // longer than any accepted hash
        "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdibafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi",
    ];
    for j in junk.iter() {
        assert!(try_deploy(&s, &farmer, j).is_none(), "accepted {:?}", j);
    }

    // nothing was paid and nothing was earned
    assert_eq!(s.opus.balance(&farmer), 0);
    assert_eq!(s.pay.balance(&farmer), paid_before);
}

/// Distinct well-formed CIDv1 strings: the last characters vary.
fn cid_n(n: u32) -> std::string::String {
    let alphabet = b"abcdefghijklmnopqrstuvwxyz234567";
    let a = alphabet[(n % 32) as usize] as char;
    let b = alphabet[((n / 32) % 32) as usize] as char;
    std::format!("bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fb{}{}i", a, b)
}

#[test]
fn m6_reward_cannot_be_farmed_with_many_tokens() {
    let s = setup();
    let farmer = member(&s);
    let treasury_before = s.opus.balance(&s.collective.address);

    // fifty real-looking CIDs in one period: fifty tokens, one reward
    for i in 0..50 {
        assert!(try_deploy(&s, &farmer, &cid_n(i)).is_some(), "deploy {} failed", i);
    }
    assert_eq!(s.opus.balance(&farmer), PUBLISHER_REWARD);
    assert_eq!(
        s.opus.balance(&s.collective.address) - treasury_before,
        OPUS_REWARD as i128 - PUBLISHER_REWARD
    );
    // the mint fee was still charged every time
    assert_eq!(s.pay.balance(&farmer), 1_000 - JOIN_FEE as i128 - 50 * MINT_FEE as i128);
}

#[test]
fn m6_reward_is_paid_again_after_the_period() {
    let s = setup();
    let author = member(&s);
    assert_eq!(s.collective.next_reward_at(&author), 0);

    s.env.ledger().with_mut(|li| li.timestamp = 1_000_000);
    assert!(try_deploy(&s, &author, &cid_n(0)).is_some());
    assert_eq!(s.opus.balance(&author), PUBLISHER_REWARD);
    assert_eq!(s.collective.next_reward_at(&author), 1_000_000 + crate::REWARD_PERIOD_SECS);

    // one second short of the period: token yes, reward no
    s.env.ledger().with_mut(|li| li.timestamp = 1_000_000 + crate::REWARD_PERIOD_SECS - 1);
    assert!(try_deploy(&s, &author, &cid_n(1)).is_some());
    assert_eq!(s.opus.balance(&author), PUBLISHER_REWARD);

    s.env.ledger().with_mut(|li| li.timestamp = 1_000_000 + crate::REWARD_PERIOD_SECS);
    assert!(try_deploy(&s, &author, &cid_n(2)).is_some());
    assert_eq!(s.opus.balance(&author), 2 * PUBLISHER_REWARD);
}

#[test]
fn m6_one_members_reward_does_not_use_up_anothers() {
    let s = setup();
    let a = member(&s);
    let b = member(&s);
    assert!(try_deploy(&s, &a, CID_V0).is_some());
    assert!(try_deploy(&s, &b, CID_V0).is_some());
    assert_eq!(s.opus.balance(&a), PUBLISHER_REWARD);
    assert_eq!(s.opus.balance(&b), PUBLISHER_REWARD);
}

// ---------------------------------------------------------------------------
// M-7
// ---------------------------------------------------------------------------

#[test]
fn m7_non_member_cannot_publish() {
    let s = setup();
    let outsider = funded(&s);
    let own = outsider.to_string();

    assert!(s.collective.try_publish_file(&outsider, &own, &st(&s, CID_V0)).is_err());
    assert!(s
        .collective
        .try_publish_encrypted_share(&outsider, &own, &st(&s, "someone"), &st(&s, CID_V0))
        .is_err());
    assert_eq!(s.pay.balance(&outsider), 1_000);
}

#[test]
fn m7_non_member_cannot_spoof_publisher() {
    let s = setup();
    let outsider = funded(&s);
    let victim = member(&s);

    assert!(s
        .collective
        .try_publish_file(&outsider, &victim.to_string(), &st(&s, CID_V0))
        .is_err());
}

#[test]
fn m7_event_names_the_caller_whatever_publisher_says() {
    // Nodes pass their encryption public key as "publisher", so it stays
    // free text; what cannot be forged is the caller recorded beside it.
    let s = setup();
    let user = member(&s);
    let victim = member(&s);
    let key = st(&s, "x25519-public-key-of-the-node");
    let before = s.pay.balance(&user);

    s.collective.publish_file(&user, &key, &st(&s, CID_V0));
    let (_, _, data) = s.env.events().all().last().unwrap();
    let evt = PublishFileEvent::try_from_val(&s.env, &data).unwrap();
    assert_eq!(evt.caller, user);
    assert_eq!(evt.publisher, key);
    assert_eq!(evt.ipfs_hash, st(&s, CID_V0));

    // Claiming someone else's name as publisher still records the real caller
    s.collective
        .publish_encrypted_share(&user, &victim.to_string(), &st(&s, "recipient"), &st(&s, CID_V0));
    let (_, _, data) = s.env.events().all().last().unwrap();
    let evt = PublishEncryptedEvent::try_from_val(&s.env, &data).unwrap();
    assert_eq!(evt.caller, user);
    assert_ne!(evt.caller, victim);

    assert_eq!(s.pay.balance(&user), before - 2 * MINT_FEE as i128);
}

#[test]
fn m7_admin_counts_as_member() {
    let s = setup();
    token::StellarAssetClient::new(&s.env, &s.pay.address).mint(&s.admin, &100);
    s.collective
        .publish_file(&s.admin, &s.admin.to_string(), &st(&s, CID_V0));
}

#[test]
fn m7_publishing_a_hash_does_not_lock_out_other_members() {
    let s = setup();
    let first = member(&s);
    let second = member(&s);
    let hash = st(&s, CID_V0);

    s.collective.publish_file(&first, &first.to_string(), &hash);
    // A member who got there first cannot stop the author publishing it
    s.collective.publish_file(&second, &second.to_string(), &hash);

    s.env.as_contract(&s.collective.address, || {
        let t = s.env.storage().temporary();
        assert!(t.has(&crate::Datakey::Published(first.clone(), hash.clone())));
        assert!(t.has(&crate::Datakey::Published(second.clone(), hash.clone())));
        // nothing is stored under the bare hash string any more
        assert!(!t.has(&hash));
    });
}

#[test]
fn m7_publish_needs_the_callers_signature() {
    let s = setup();
    let user = member(&s);
    s.env.set_auths(&[]);
    assert!(s
        .collective
        .try_publish_file(&user, &user.to_string(), &st(&s, CID_V0))
        .is_err());
}

// ---------------------------------------------------------------------------
// L-3: storage lifetime is extended
// ---------------------------------------------------------------------------

use crate::{Datakey, TTL_BUMP, TTL_THRESHOLD};
use soroban_sdk::testutils::storage::{Instance as _, Persistent as _};

fn ttl_of(s: &Setup, key: &Datakey) -> u32 {
    s.env
        .as_contract(&s.collective.address, || s.env.storage().persistent().get_ttl(key))
}

fn instance_ttl(s: &Setup) -> u32 {
    s.env
        .as_contract(&s.collective.address, || s.env.storage().instance().get_ttl())
}

#[test]
fn l3_writes_extend_what_they_touch() {
    let s = setup();
    let who = member(&s);
    assert!(try_deploy(&s, &who, CID_V0).is_some());

    assert_eq!(instance_ttl(&s), TTL_BUMP);
    for key in [
        Datakey::Collective,
        Datakey::AdminList,
        Datakey::Member(who.clone()),
        Datakey::LastReward(who.clone()),
    ] {
        assert_eq!(ttl_of(&s, &key), TTL_BUMP, "{:?}", key);
    }
}

#[test]
fn l3_anyone_can_extend_an_idle_collective() {
    let s = setup();
    let who = member(&s);

    s.env.ledger().with_mut(|li| {
        li.sequence_number += TTL_BUMP - TTL_THRESHOLD + 100;
    });
    assert!(ttl_of(&s, &Datakey::Collective) < TTL_THRESHOLD);
    assert!(ttl_of(&s, &Datakey::Member(who.clone())) < TTL_THRESHOLD);

    // no signature needed
    s.env.set_auths(&[]);
    s.collective.extend_ttl();
    s.collective.extend_member_ttl(&who);

    assert_eq!(instance_ttl(&s), TTL_BUMP);
    assert_eq!(ttl_of(&s, &Datakey::Collective), TTL_BUMP);
    assert_eq!(ttl_of(&s, &Datakey::AdminList), TTL_BUMP);
    assert_eq!(ttl_of(&s, &Datakey::Member(who.clone())), TTL_BUMP);

    // an address that is not a member is not an error
    s.collective.extend_member_ttl(&Address::generate(&s.env));
}

// ---------------------------------------------------------------------------
// L-4: the OPUS treasury share and OPUS mint authority can be moved
// ---------------------------------------------------------------------------

#[test]
fn l4_treasury_share_can_be_withdrawn_by_an_admin() {
    let s = setup();
    let who = member(&s);
    let recipient = Address::generate(&s.env);
    assert!(try_deploy(&s, &who, CID_V0).is_some());

    let share = OPUS_REWARD as i128 - PUBLISHER_REWARD;
    assert_eq!(s.opus.balance(&s.collective.address), share);

    // not for members, and not without the admin's signature
    assert!(s.collective.try_withdraw_opus(&who, &who).is_err());
    assert_eq!(s.opus.balance(&s.collective.address), share);

    assert_eq!(s.collective.withdraw_opus(&s.admin, &recipient), share);
    assert_eq!(s.opus.balance(&recipient), share);
    assert_eq!(s.opus.balance(&s.collective.address), 0);

    // nothing left
    assert!(s.collective.try_withdraw_opus(&s.admin, &recipient).is_err());
}

#[test]
fn l4_withdraw_opus_needs_the_admins_signature() {
    let s = setup();
    let who = member(&s);
    assert!(try_deploy(&s, &who, CID_V0).is_some());
    let share = s.opus.balance(&s.collective.address);

    s.env.set_auths(&[]);
    assert!(s.collective.try_withdraw_opus(&s.admin, &who).is_err());
    assert_eq!(s.opus.balance(&s.collective.address), share);
}

#[test]
fn l4_initial_admin_can_hand_over_opus_mint_authority() {
    let s = setup();
    let who = member(&s);
    let second_admin = Address::generate(&s.env);
    let successor = Address::generate(&s.env);
    s.collective.add_admin(&s.admin, &second_admin);
    let opus_admin = token::StellarAssetClient::new(&s.env, &s.opus.address);
    assert_eq!(opus_admin.admin(), s.collective.address);
    assert!(s.collective.is_opus_admin());

    // an added admin cannot take the mint authority
    assert!(s.collective.try_set_opus_admin(&second_admin, &successor).is_err());
    assert!(s.collective.try_set_opus_admin(&who, &successor).is_err());
    assert_eq!(opus_admin.admin(), s.collective.address);

    s.collective.set_opus_admin(&s.admin, &successor);
    assert_eq!(opus_admin.admin(), successor);
    assert!(!s.collective.is_opus_admin());

    // the successor mints; the collective still deploys tokens, unrewarded
    opus_admin.mint(&who, &7);
    assert!(try_deploy(&s, &who, CID_V0).is_some());
    assert_eq!(s.opus.balance(&who), 7);
    assert_eq!(s.opus.balance(&s.collective.address), 0);
}

#[test]
fn l4_set_opus_admin_needs_the_initial_admins_signature() {
    let s = setup();
    let successor = Address::generate(&s.env);
    s.env.set_auths(&[]);
    assert!(s.collective.try_set_opus_admin(&s.admin, &successor).is_err());
    assert_eq!(
        token::StellarAssetClient::new(&s.env, &s.opus.address).admin(),
        s.collective.address
    );
}
