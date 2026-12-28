use soroban_sdk::{symbol_short, Address, Env, token};

use crate::types::{
    DataKey, PinService, PinSlot, RefundOwedEvent, UnpinEvent, EPOCH_LENGTH, NUM_SLOTS,
};
use crate::storage::{storage_has, storage_remove};

pub fn current_epoch(env: &Env, start_ledger: u32) -> u32 {
    (env.ledger().sequence() - start_ledger) / EPOCH_LENGTH
}

pub fn slot_created_epoch(slot: &PinSlot, start_ledger: u32) -> u32 {
    (slot.created_at - start_ledger) / EPOCH_LENGTH
}

pub fn is_expired(slot: &PinSlot, env: &Env, config: &PinService) -> bool {
    current_epoch(env, config.start_ledger) - slot_created_epoch(slot, config.start_ledger)
        >= config.max_cycles
}

pub fn find_available_slot(env: &Env, config: &PinService) -> Option<u32> {
    for i in 0..NUM_SLOTS {
        let key = DataKey::Slot(i);
        if !storage_has(env, &key) {
            return Some(i);
        }
        // Check if slot is expired
        let slot: PinSlot = env.storage().persistent().get(&key).unwrap();
        if is_expired(&slot, env, config) {
            return Some(i);
        }
    }
    None
}

/// Return a freed slot's remaining escrow to its publisher.
///
/// The publisher is not the caller on these paths (someone else's create_pin,
/// the permissionless clear_expired_slot, an admin's force_clear_slot), so a
/// publisher that cannot receive the token (merged account, missing or frozen
/// trustline) must not be able to make the call fail and keep its slot
/// occupied. If the transfer fails the amount is recorded as claimable by
/// that publisher (see claim_refund) and stays in the contract; it is never
/// counted as fees. Returns true if the transfer went through.
pub fn refund_escrow(
    env: &Env,
    token_client: &token::Client,
    publisher: &Address,
    amount: u32,
) -> bool {
    if amount == 0 {
        return true;
    }
    let sent = matches!(
        token_client.try_transfer(
            &env.current_contract_address(),
            publisher,
            &(amount as i128),
        ),
        Ok(Ok(()))
    );
    if sent {
        return true;
    }

    let key = DataKey::Refund(publisher.clone());
    let owed: i128 = env.storage().persistent().get(&key).unwrap_or(0) + amount as i128;
    env.storage().persistent().set(&key, &owed);
    env.events().publish(
        (symbol_short!("REFUND"), symbol_short!("owed")),
        RefundOwedEvent {
            publisher: publisher.clone(),
            amount,
            owed,
        },
    );
    false
}

pub fn lazy_cleanup(env: &Env, slot_id: u32, config: &PinService, token_client: &token::Client) {
    let key = DataKey::Slot(slot_id);
    if !storage_has(env, &key) {
        return;
    }

    let slot: PinSlot = env.storage().persistent().get(&key).unwrap();
    if !is_expired(&slot, env, config) {
        return;
    }

    // Refund remaining escrow to publisher; an undeliverable refund becomes
    // claimable instead of failing the unrelated caller's transaction
    refund_escrow(env, token_client, &slot.publisher, slot.escrow_balance);

    let cid_hash = slot.cid_hash.clone();

    // Delete slot entry
    storage_remove(env, &key);

    // Emit UNPIN event
    let event = UnpinEvent {
        slot_id,
        cid_hash,
    };
    env.events()
        .publish((symbol_short!("UNPIN"), symbol_short!("request")), event);
}

/// True if `publisher` already has a live slot for this CID. The check is per
/// publisher: a global check would let anyone who sees a CID hold a minimum
/// pin for it and keep its real publisher out.
pub fn check_duplicate_cid(
    env: &Env,
    publisher: &Address,
    cid_hash: &soroban_sdk::BytesN<32>,
    config: &PinService,
) -> bool {
    for i in 0..NUM_SLOTS {
        let key = DataKey::Slot(i);
        if storage_has(env, &key) {
            let slot: PinSlot = env.storage().persistent().get(&key).unwrap();
            if !is_expired(&slot, env, config)
                && slot.publisher == *publisher
                && slot.cid_hash == *cid_hash
            {
                return true;
            }
        }
    }
    false
}

pub fn delete_slot(env: &Env, slot_id: u32) {
    storage_remove(env, &DataKey::Slot(slot_id));
}
