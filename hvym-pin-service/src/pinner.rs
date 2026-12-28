use soroban_sdk::{symbol_short, Address, Env, String, Vec, token};

use crate::types::{
    DataKey, FlagEvent, JoinPinnerEvent, PinService, Pinner, RemovePinnerEvent, SlashEvent,
    REVIEW_PERIOD_SECS,
};
use crate::storage::{storage_has, storage_remove};
use crate::admin::require_admin_auth;

pub fn join_as_pinner(
    env: &Env,
    caller: &Address,
    node_id: String,
    multiaddr: String,
    min_price: u32,
    config: &mut PinService,
    token_client: &token::Client,
) -> Pinner {
    caller.require_auth();

    let key = DataKey::Pinner(caller.clone());
    if storage_has(env, &key) {
        panic!("already pinner");
    }

    // Transfer join_fee + pinner_stake
    let total = config.join_fee as i128 + config.pinner_stake as i128;
    token_client.transfer(caller, &env.current_contract_address(), &total);

    // Track join_fee in fees_collected
    config.fees_collected += config.join_fee as i128;

    let pinner = Pinner {
        address: caller.clone(),
        node_id: node_id.clone(),
        multiaddr,
        min_price,
        joined_at: env.ledger().timestamp(),
        pins_completed: 0,
        flags: 0,
        staked: config.pinner_stake,
        active: true,
    };

    env.storage().persistent().set(&key, &pinner);

    // Increment pinner count
    let count: u32 = env
        .storage()
        .persistent()
        .get(&DataKey::PinnerCount)
        .unwrap_or(0);
    env.storage()
        .persistent()
        .set(&DataKey::PinnerCount, &(count + 1));

    // Emit JOIN event
    let event = JoinPinnerEvent {
        pinner: caller.clone(),
        node_id,
    };
    env.events()
        .publish((symbol_short!("JOIN"), symbol_short!("pinner")), event);

    pinner
}

pub fn update_pinner(
    env: &Env,
    caller: &Address,
    node_id: Option<String>,
    multiaddr: Option<String>,
    min_price: Option<u32>,
    active: Option<bool>,
) -> Pinner {
    caller.require_auth();

    let key = DataKey::Pinner(caller.clone());
    if !storage_has(env, &key) {
        panic!("not pinner");
    }

    let mut pinner: Pinner = env.storage().persistent().get(&key).unwrap();

    if let Some(nid) = node_id {
        pinner.node_id = nid;
    }
    if let Some(ma) = multiaddr {
        pinner.multiaddr = ma;
    }
    if let Some(mp) = min_price {
        pinner.min_price = mp;
    }
    if let Some(a) = active {
        // A slashed pinner stays out: it may leave and join again with a
        // fresh stake, but it cannot switch itself back on.
        if a && storage_has(env, &DataKey::Slashed(caller.clone())) {
            panic!("pinner slashed");
        }
        pinner.active = a;
    }

    env.storage().persistent().set(&key, &pinner);
    pinner
}

pub fn leave_as_pinner(
    env: &Env,
    caller: &Address,
    _config: &PinService,
    token_client: &token::Client,
) -> u32 {
    caller.require_auth();

    let key = DataKey::Pinner(caller.clone());
    if !storage_has(env, &key) {
        panic!("not pinner");
    }

    let pinner: Pinner = env.storage().persistent().get(&key).unwrap();

    // A pinner that has reached the flag threshold cannot walk away from a
    // pending decision, but only for a limited time: if no admin has acted
    // by the end of the review period the stake is theirs to take.
    if let Some(started) = review_started(env, caller) {
        if env.ledger().timestamp() < started.saturating_add(REVIEW_PERIOD_SECS) {
            panic!("under review");
        }
    }

    // Whatever is still staked goes back, paused or not. A slashed pinner
    // has nothing staked.
    let refund = pinner.staked;
    if refund > 0 {
        token_client.transfer(
            &env.current_contract_address(),
            caller,
            &(refund as i128),
        );
    }

    // Remove pinner storage and everything recorded against it
    storage_remove(env, &key);
    clear_flag_records(env, caller);
    storage_remove(env, &DataKey::Slashed(caller.clone()));

    // Decrement pinner count
    let count: u32 = env
        .storage()
        .persistent()
        .get(&DataKey::PinnerCount)
        .unwrap_or(1);
    if count > 0 {
        env.storage()
            .persistent()
            .set(&DataKey::PinnerCount, &(count - 1));
    }

    // Emit REMOVE event
    let event = RemovePinnerEvent {
        pinner: caller.clone(),
    };
    env.events()
        .publish((symbol_short!("REMOVE"), symbol_short!("pinner")), event);

    refund
}

pub fn remove_pinner(
    env: &Env,
    admin: &Address,
    pinner_addr: &Address,
    _config: &PinService,
    token_client: &token::Client,
) -> bool {
    require_admin_auth(env, admin);

    let key = DataKey::Pinner(pinner_addr.clone());
    if !storage_has(env, &key) {
        panic!("not pinner");
    }

    let pinner: Pinner = env.storage().persistent().get(&key).unwrap();

    // Admin removal returns stake (not punitive)
    if pinner.staked > 0 {
        token_client.transfer(
            &env.current_contract_address(),
            pinner_addr,
            &(pinner.staked as i128),
        );
    }

    // Remove pinner storage and everything recorded against it
    storage_remove(env, &key);
    clear_flag_records(env, pinner_addr);
    storage_remove(env, &DataKey::Slashed(pinner_addr.clone()));

    // Decrement pinner count
    let count: u32 = env
        .storage()
        .persistent()
        .get(&DataKey::PinnerCount)
        .unwrap_or(1);
    if count > 0 {
        env.storage()
            .persistent()
            .set(&DataKey::PinnerCount, &(count - 1));
    }

    // Emit REMOVE event
    let event = RemovePinnerEvent {
        pinner: pinner_addr.clone(),
    };
    env.events()
        .publish((symbol_short!("REMOVE"), symbol_short!("pinner")), event);

    true
}

/// When the pinner reached the flag threshold, if it has.
pub fn review_started(env: &Env, pinner_addr: &Address) -> Option<u64> {
    env.storage()
        .persistent()
        .get(&DataKey::Review(pinner_addr.clone()))
}

/// Forget every flag recorded against a pinner.
fn clear_flag_records(env: &Env, pinner_addr: &Address) {
    let flaggers_key = DataKey::Flaggers(pinner_addr.clone());
    let flaggers: Vec<Address> = env
        .storage()
        .persistent()
        .get(&flaggers_key)
        .unwrap_or_else(|| Vec::new(env));
    for flagger in flaggers.iter() {
        storage_remove(env, &DataKey::Flagged(flagger, pinner_addr.clone()));
    }
    storage_remove(env, &flaggers_key);
    storage_remove(env, &DataKey::Review(pinner_addr.clone()));
}

/// Report a pinner.
///
/// A flag is a report and nothing more. It never moves anyone's stake and
/// never switches a pinner off: an identity that can flag costs one join
/// fee, so the number of flags proves nothing by itself. Reaching the
/// threshold puts the pinner under review, and an admin then either slashes
/// it (slash_pinner) or dismisses the reports (clear_flags).
pub fn flag_pinner(
    env: &Env,
    caller: &Address,
    pinner_addr: &Address,
    config: &PinService,
) -> u32 {
    caller.require_auth();

    // Caller must be a registered, active pinner
    let caller_key = DataKey::Pinner(caller.clone());
    if !storage_has(env, &caller_key) {
        panic!("not pinner");
    }
    let flagger: Pinner = env.storage().persistent().get(&caller_key).unwrap();
    if !flagger.active {
        panic!("pinner inactive");
    }

    // Cannot flag yourself
    if caller == pinner_addr {
        panic!("cannot flag self");
    }

    // Target must be a registered pinner
    let pinner_key = DataKey::Pinner(pinner_addr.clone());
    if !storage_has(env, &pinner_key) {
        panic!("not pinner");
    }
    let mut pinner: Pinner = env.storage().persistent().get(&pinner_key).unwrap();

    // A slashed pinner has already been dealt with
    if storage_has(env, &DataKey::Slashed(pinner_addr.clone())) {
        panic!("pinner slashed");
    }

    // Once under review there is nothing more to report; this also keeps
    // the list of flaggers no longer than the threshold.
    // A review that ran out with no admin decision is over: its reports
    // are dropped and this flag starts a fresh count.
    if let Some(started) = review_started(env, pinner_addr) {
        if env.ledger().timestamp() < started.saturating_add(REVIEW_PERIOD_SECS) {
            panic!("under review");
        }
        clear_flag_records(env, pinner_addr);
        pinner.flags = 0;
    }

    // Check duplicate flag
    let flag_key = DataKey::Flagged(caller.clone(), pinner_addr.clone());
    if storage_has(env, &flag_key) {
        panic!("already flagged");
    }

    // Store flag record
    env.storage().persistent().set(&flag_key, &true);

    // Add caller to flaggers vec
    let flaggers_key = DataKey::Flaggers(pinner_addr.clone());
    let mut flaggers: Vec<Address> = env
        .storage()
        .persistent()
        .get(&flaggers_key)
        .unwrap_or_else(|| Vec::new(env));
    flaggers.push_back(caller.clone());
    env.storage()
        .persistent()
        .set(&flaggers_key, &flaggers);

    pinner.flags += 1;
    let flags = pinner.flags;
    env.storage().persistent().set(&pinner_key, &pinner);

    if config.flag_threshold > 0 && flags >= config.flag_threshold {
        env.storage()
            .persistent()
            .set(&DataKey::Review(pinner_addr.clone()), &env.ledger().timestamp());
    }

    let event = FlagEvent {
        pinner: pinner_addr.clone(),
        flagger: caller.clone(),
        flags,
    };
    env.events()
        .publish((symbol_short!("FLAG"), symbol_short!("pinner")), event);

    flags
}

/// Admin decision against a pinner under review: its stake goes to the
/// service's fees and it is switched off. Nobody who flagged is paid.
pub fn slash_pinner(
    env: &Env,
    admin: &Address,
    pinner_addr: &Address,
    config: &mut PinService,
) -> u32 {
    require_admin_auth(env, admin);

    let key = DataKey::Pinner(pinner_addr.clone());
    if !storage_has(env, &key) {
        panic!("not pinner");
    }
    let mut pinner: Pinner = env.storage().persistent().get(&key).unwrap();

    // Slashing is the answer to a review, and only while that review is
    // open. A pinner whose review period ran out without a decision, or
    // who was never put under review (for example because the threshold
    // was lowered under an existing flag count), cannot be slashed.
    match review_started(env, pinner_addr) {
        Some(started)
            if env.ledger().timestamp() < started.saturating_add(REVIEW_PERIOD_SECS) => {}
        Some(_) => panic!("review period over"),
        None => panic!("not under review"),
    }
    if config.flag_threshold == 0 || pinner.flags < config.flag_threshold {
        panic!("not enough flags");
    }

    let amount = pinner.staked;
    config.fees_collected += amount as i128;
    pinner.staked = 0;
    pinner.active = false;
    pinner.flags = 0;
    env.storage().persistent().set(&key, &pinner);
    env.storage()
        .persistent()
        .set(&DataKey::Slashed(pinner_addr.clone()), &true);
    clear_flag_records(env, pinner_addr);

    let event = SlashEvent {
        pinner: pinner_addr.clone(),
        amount,
    };
    env.events()
        .publish((symbol_short!("SLASH"), symbol_short!("pinner")), event);

    amount
}

/// Admin decision for a pinner: the reports are dismissed and its flag
/// count starts again from zero.
pub fn clear_flags(env: &Env, admin: &Address, pinner_addr: &Address) -> bool {
    require_admin_auth(env, admin);

    let key = DataKey::Pinner(pinner_addr.clone());
    if !storage_has(env, &key) {
        panic!("not pinner");
    }
    let mut pinner: Pinner = env.storage().persistent().get(&key).unwrap();
    pinner.flags = 0;
    env.storage().persistent().set(&key, &pinner);
    clear_flag_records(env, pinner_addr);
    true
}
