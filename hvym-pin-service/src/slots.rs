use soroban_sdk::{symbol_short, Address, Env, token};

use crate::types::{
    DataKey, PinService, PinSlot, RefundOwedEvent, UnpinEvent, DEFAULT_PUBLISHER_SLOT_CAP,
    EPOCH_LENGTH, NUM_SLOTS, SURCHARGE_FREE_SLOTS,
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

/// (live slots in total, live slots held by `publisher`). Expired slots are
/// not counted: anyone can clear them and create_pin reuses them.
pub fn count_live_slots(env: &Env, publisher: Option<&Address>, config: &PinService) -> (u32, u32) {
    let mut live = 0;
    let mut held = 0;
    for i in 0..NUM_SLOTS {
        let key = DataKey::Slot(i);
        if storage_has(env, &key) {
            let slot: PinSlot = env.storage().persistent().get(&key).unwrap();
            if !is_expired(&slot, env, config) {
                live += 1;
                if publisher == Some(&slot.publisher) {
                    held += 1;
                }
            }
        }
    }
    (live, held)
}

/// Most live slots one publisher may hold.
pub fn publisher_slot_cap(env: &Env) -> u32 {
    env.storage()
        .persistent()
        .get(&DataKey::PublisherSlotCap)
        .unwrap_or(DEFAULT_PUBLISHER_SLOT_CAP)
}

/// Fee for taking a slot when `live` slots are already taken.
///
/// The base pin_fee applies while at most half of the slots are in use.
/// After that the fee doubles for each further live slot (2x, 4x, 8x, 16x,
/// 32x for the last one), so occupying the whole service costs 67 pin fees
/// per slot lifetime instead of 10, and the slots that keep the service
/// usable for others are the expensive ones. The fee is not refunded on
/// cancel_pin.
pub fn pin_fee_at(pin_fee: u32, live: u32) -> i128 {
    let doublings = live.saturating_sub(SURCHARGE_FREE_SLOTS - 1).min(NUM_SLOTS);
    (pin_fee as i128) << doublings
}

pub fn delete_slot(env: &Env, slot_id: u32) {
    storage_remove(env, &DataKey::Slot(slot_id));
}
