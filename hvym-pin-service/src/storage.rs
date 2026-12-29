use soroban_sdk::{Env, IntoVal, TryFromVal, Val};

use crate::types::{DataKey, Kind, NUM_SLOTS, TTL_BUMP, TTL_THRESHOLD};

// Storage lifetime (L-3). Persistent entries and the contract instance are
// archived when their TTL runs out, and a call that needs an archived entry
// fails until someone pays to restore it. Every write extends what it
// writes (pset), every state-changing call extends the instance and the
// entries all calls depend on (touch), and the contract's extend_* functions
// let anyone do the same for entries that are only being read.

pub fn bump(env: &Env, key: &DataKey) {
    if env.storage().persistent().has(key) {
        env.storage()
            .persistent()
            .extend_ttl(key, TTL_THRESHOLD, TTL_BUMP);
    }
}

/// Persistent set that also extends the entry's lifetime.
pub fn pset<V: IntoVal<Env, Val>>(env: &Env, key: &DataKey, value: &V) {
    env.storage().persistent().set(key, value);
    env.storage()
        .persistent()
        .extend_ttl(key, TTL_THRESHOLD, TTL_BUMP);
}

/// Extend the instance and the entries every call depends on.
pub fn touch(env: &Env) {
    env.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_BUMP);
    bump(env, &DataKey::PinService);
    bump(env, &DataKey::AdminList);
    bump(env, &DataKey::Admin);
    bump(env, &DataKey::PinnerCount);
    bump(env, &DataKey::PublisherSlotCap);
}

/// touch, plus every slot that exists.
pub fn touch_all(env: &Env) {
    touch(env);
    for i in 0..NUM_SLOTS {
        bump(env, &DataKey::Slot(i));
    }
}

/// Everything recorded for one address as pinner or publisher.
pub fn bump_account(env: &Env, address: &soroban_sdk::Address) {
    bump(env, &DataKey::Pinner(address.clone()));
    bump(env, &DataKey::Flaggers(address.clone()));
    bump(env, &DataKey::Review(address.clone()));
    bump(env, &DataKey::Slashed(address.clone()));
    bump(env, &DataKey::Refund(address.clone()));
}

pub fn storage_g<T: IntoVal<Env, Val> + TryFromVal<Env, Val>>(
    env: Env,
    kind: Kind,
    key: DataKey,
) -> Option<T> {
    match kind {
        Kind::Instance => env.storage().instance().get(&key),
        Kind::Permanent => env.storage().persistent().get(&key),
        Kind::Temporary => env.storage().temporary().get(&key),
    }
}

pub fn storage_p<T: IntoVal<Env, Val>>(env: Env, value: T, kind: Kind, key: DataKey) -> bool {
    match kind {
        Kind::Instance => {
            env.storage().instance().set(&key, &value);
            true
        }
        Kind::Permanent => {
            env.storage().persistent().set(&key, &value);
            true
        }
        Kind::Temporary => {
            env.storage().temporary().set(&key, &value);
            true
        }
    }
}

pub fn storage_has(env: &Env, key: &DataKey) -> bool {
    env.storage().persistent().has(key)
}

pub fn storage_remove(env: &Env, key: &DataKey) {
    env.storage().persistent().remove(key);
}
