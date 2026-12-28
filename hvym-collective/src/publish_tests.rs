#![cfg(test)]

//! M-6: file token identity is (caller, ipfs_hash) and the hash must look
//! like a CID. M-7: publish_file / publish_encrypted_share are for members,
//! the publisher is the authenticated caller, and the hash -> publisher
//! record cannot be overwritten by someone else.
//!
//! All of these run against the natively registered contract.

use crate::{CollectiveContract, CollectiveContractClient, PublishEncryptedEvent, PublishFileEvent};
use soroban_sdk::testutils::{Address as _, Events};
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
    assert_eq!(s.opus.balance(&author), 2 * PUBLISHER_REWARD);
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
fn m7_member_cannot_name_another_publisher() {
    let s = setup();
    let liar = member(&s);
    let victim = member(&s);
    let before = s.pay.balance(&liar);

    assert!(s
        .collective
        .try_publish_file(&liar, &victim.to_string(), &st(&s, CID_V0))
        .is_err());
    assert!(s
        .collective
        .try_publish_file(&liar, &st(&s, "SomePublisher"), &st(&s, CID_V0))
        .is_err());
    assert!(s
        .collective
        .try_publish_encrypted_share(&liar, &victim.to_string(), &st(&s, "someone"), &st(&s, CID_V0))
        .is_err());
    assert_eq!(s.pay.balance(&liar), before);
}

#[test]
fn m7_member_publishes_as_itself() {
    let s = setup();
    let user = member(&s);
    let own = user.to_string();
    let before = s.pay.balance(&user);

    s.collective.publish_file(&user, &own, &st(&s, CID_V0));
    let (_, _, data) = s.env.events().all().last().unwrap();
    let evt = PublishFileEvent::try_from_val(&s.env, &data).unwrap();
    assert_eq!(evt.publisher, own);
    assert_eq!(evt.ipfs_hash, st(&s, CID_V0));

    s.collective
        .publish_encrypted_share(&user, &own, &st(&s, "recipient"), &st(&s, CID_V0));
    let (_, _, data) = s.env.events().all().last().unwrap();
    let evt = PublishEncryptedEvent::try_from_val(&s.env, &data).unwrap();
    assert_eq!(evt.publisher, own);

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
fn m7_publish_record_cannot_be_overwritten_by_another_member() {
    let s = setup();
    let first = member(&s);
    let second = member(&s);
    let hash = st(&s, CID_V0);

    s.collective.publish_file(&first, &first.to_string(), &hash);
    assert!(s
        .collective
        .try_publish_file(&second, &second.to_string(), &hash)
        .is_err());

    // the record is namespaced and still names the first publisher
    s.env.as_contract(&s.collective.address, || {
        let owner: Address = s
            .env
            .storage()
            .temporary()
            .get(&crate::Datakey::Published(hash.clone()))
            .unwrap();
        assert_eq!(owner, first);
        // nothing is stored under the bare hash string any more
        assert!(!s.env.storage().temporary().has(&hash));
    });

    // the original publisher may publish it again, others may publish other hashes
    s.collective.publish_file(&first, &first.to_string(), &hash);
    s.collective
        .publish_file(&second, &second.to_string(), &st(&s, CID_V0_B));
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
