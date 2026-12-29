#![no_std]

use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short, Address, Env, IntoVal,
    TryFromVal, Val, Vec, Error, Symbol, String, token,
};

// Event types
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinEvent {
    pub member: Address,
    pub name: String,
    pub canon: String,
    pub amount: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoveEvent {
    pub member: Address,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminEvent {
    pub admin: Address,
}

const ID: Symbol = symbol_short!("ROSTER");
const ADMIN: Symbol = symbol_short!("admin");
const HEAVYMETA: Symbol = symbol_short!("HVYM");
const MAX_STRING_LENGTH: u32 = 100;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Datakey {
    Member(Address),
    Roster,
    Admin,
    AdminList,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Member {
    pub address: Address,
    pub name: String,
    pub canon: String,
    pub paid: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Roster {
   pub symbol: Symbol,
   pub join_fee: u32,
   pub pay_token: Address,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Kind {
    Instance,
    Permanent,
    Temporary,
}

#[contract]
pub struct RosterContract;

#[contractimpl]
impl RosterContract {
    
    pub fn __constructor(e: Env, admin: Address, join_fee: u32, token: Address) {
        // Initialize admin list with the initial admin
        let mut admin_list = Vec::new(&e);
        admin_list.push_back(admin.clone());
        
        // Set up the roster
        let roster = Roster {
            symbol: HEAVYMETA,
            join_fee,
            pay_token: token,
        };

        // Store all data
        e.storage().instance().set(&ADMIN, &admin);
        pset(&e, &Datakey::Admin, &admin);
        pset(&e, &Datakey::AdminList, &admin_list);
        pset(&e, &Datakey::Roster, &roster);
    }

    pub fn fund_contract(e: Env, caller: Address, fund_amount: u32) -> i128 {
        touch(&e);

        caller.require_auth();

        let roster: Roster = storage_g(e.clone(), Kind::Permanent, Datakey::Roster).expect("could not find roster");
        let client = token::Client::new(&e, &roster.pay_token);
        let balance = client.balance(&caller);
        let amount = fund_amount as i128;

        if !validate_negative_amount(amount as i128) {
            panic!("invalid amount, must be non-negative");
        }

        if amount == 0 {
            panic!("cannot fund with zero");
        }

        if balance < amount{
            panic!("not enough to fund");
        }

        client.transfer(&caller, &e.current_contract_address(), &amount);

        amount
    }

    pub fn join(e: Env, caller: Address, member: Address, name: String, canon: String) {
        // Admin-gated: only admins (or the portal / collective acting as admin)
        // can add a member to the roster. Prevents any funded Stellar account
        // from joining directly.
        RosterContract::require_admin_auth(e.clone(), caller.clone());

        // Member must also authorize — they are still paying the join fee.
        member.require_auth();

        // Validate input lengths
        if name.len() as u32 > MAX_STRING_LENGTH || canon.len() as u32 > MAX_STRING_LENGTH {
            panic!("name and canon must be {} characters or less", MAX_STRING_LENGTH);
        }

        // Get roster and check if member already exists
        let roster: Roster = storage_g(e.clone(), Kind::Permanent, Datakey::Roster).expect("could not find roster");

        if e.storage().persistent().has(&Datakey::Member(member.clone())) {
            panic!("already part of roster");
        }

        // Transfer join fee from the joining member
        let client = token::Client::new(&e, &roster.pay_token);
        let join_fee = roster.join_fee as i128;

        client.transfer(&member, &e.current_contract_address(), &join_fee);

        // Create and store member
        let member_record = Member {
            address: member.clone(),
            name: name.clone(),
            canon: canon.clone(),
            paid: roster.join_fee,
        };

        pset(&e, &Datakey::Member(member.clone()), &member_record);

        // Emit join event
        let event = JoinEvent {
            member,
            name,
            canon,
            amount: roster.join_fee,
        };
        e.events().publish((symbol_short!("JOIN"), symbol_short!("member")), event);
    }

    pub fn withdraw(e:Env, caller: Address, recipient: Address)-> Result<bool, Error> {
        RosterContract::require_admin_auth(e.clone(), caller.clone());
        let roster: Roster = storage_g(e.clone(), Kind::Permanent, Datakey::Roster).expect("could not find roster");
        let client = token::Client::new(&e, &roster.pay_token);
        let join_fee = roster.join_fee as i128;
        let totalfees = client.balance(&e.current_contract_address());

        if totalfees < join_fee {
            panic!("not enough collected to withdraw");
        }

        client.transfer(&e.current_contract_address(), &recipient, &totalfees);

        Ok(true)
    }

    pub fn symbol(e: Env) -> Symbol {
        let roster: Roster = storage_g(e.clone(), Kind::Permanent, Datakey::Roster).expect("could not find roster");
        roster.symbol
    }

    pub fn join_fee(e: Env) -> i128 {
        let roster: Roster = storage_g(e.clone(), Kind::Permanent, Datakey::Roster).expect("could not find roster");
        roster.join_fee as i128
    }

    pub fn member_paid(e: Env, caller: Address) -> u32 {
        caller.require_auth();
        e.storage()
            .persistent()
            .get::<Datakey, Member>(&Datakey::Member(caller))
            .map(|member| member.paid)
            .unwrap_or(0)
    }

    /// Get the canon for a member
    ///
    /// # Arguments
    /// * `e` - The environment
    /// * `member_address` - The address of the member to query
    ///
    /// # Returns
    /// * `Option<String>` - The member's canon if they exist, None otherwise
    pub fn get_canon(e: Env, member_address: Address) -> Option<String> {
        e.storage()
            .persistent()
            .get::<Datakey, Member>(&Datakey::Member(member_address))
            .map(|member| member.canon)
    }

    pub fn is_member(e: Env, caller: Address) -> bool {
        let this_contract = e.current_contract_address();

        caller == this_contract || Self::is_admin(e.clone(), caller.clone()) || e.storage().persistent().has(&Datakey::Member(caller))
    }

    pub fn remove(e: Env, admin_caller: Address, member_to_remove: Address) -> bool {
        // Only an admin who signed this call may remove members. Being named
        // as the caller is not enough: the admin list is public.
        Self::require_admin_auth(e.clone(), admin_caller.clone());

        // If the member is an admin, use the admin removal path
        if Self::is_admin(e.clone(), member_to_remove.clone()) {
            return Self::remove_admin_unchecked(e, member_to_remove);
        }

        // Handle regular member removal
        if !e.storage().persistent().has(&Datakey::Member(member_to_remove.clone())) {
            return false;
        }

        e.storage().persistent().remove(&Datakey::Member(member_to_remove.clone()));

        // Publish remove event
        e.events().publish((symbol_short!("REMOVE"), symbol_short!("member")), RemoveEvent {
            member: member_to_remove.clone(),
        });
        
        true
    }
    
    /// Update the canon for a member
    /// 
    /// # Arguments
    /// * `e` - The environment
    /// * `caller` - The address of the member updating their canon (must be the member themselves or an admin)
    /// * `member_address` - The address of the member whose canon is being updated
    /// * `new_canon` - The new canon string (max 100 characters)
    /// 
    /// # Returns
    /// * `bool` - True if the update was successful
    pub fn update_canon(e: Env, caller: Address, member_address: Address, new_canon: String) -> bool {
        touch(&e);
        // The caller must have signed this call. Without this, anyone could
        // pass a member's (or an admin's) address as the caller.
        caller.require_auth();

        // Input validation
        if new_canon.len() as u32 > MAX_STRING_LENGTH {
            panic!("canon must be {} characters or less", MAX_STRING_LENGTH);
        }
        
        // Only allow admins or the member themselves to update the canon
        let is_admin = Self::is_admin(e.clone(), caller.clone());
        let is_self = caller == member_address;
        
        if !is_admin && !is_self {
            panic!("unauthorized: only admins or the member themselves can update canon");
        }
        
        // Get the member data
        let mut member: Member = e.storage()
            .persistent()
            .get(&Datakey::Member(member_address.clone()))
            .unwrap_or_else(|| panic!("member not found: {:?}", member_address));
        
        // Update the canon
        member.canon = new_canon;
        
        // Save the updated member data
        pset(&e, &Datakey::Member(member_address), &member);
        
        true
    }

    pub fn update_join_fee(e: Env, caller: Address, new_fee: u32) -> i128 {
        RosterContract::require_admin_auth(e.clone(), caller.clone());
        let  mut roster: Roster = storage_g(e.clone(), Kind::Permanent, Datakey::Roster).expect("could not find roster");
        roster.join_fee = new_fee;

        if !validate_negative_amount(new_fee as i128) {
            panic!("invalid amount, must be non-negative");
        }

        storage_p(e, roster, Kind::Permanent, Datakey::Roster);
        new_fee as i128
    }

    pub fn add_admin(e: Env, caller: Address, new_admin: Address) -> bool {
        RosterContract::require_admin_auth(e.clone(), caller.clone());

        let mut admin_list: Vec<Address> = e.storage().persistent().get(&Datakey::AdminList).unwrap();

        // Check if admin already exists
        if admin_list.contains(&new_admin) {
            panic!("admin already exists");
        }

        admin_list.push_back(new_admin.clone());
        pset(&e, &Datakey::AdminList, &admin_list);

        // Emit admin added event
        let event = AdminEvent {
            admin: new_admin,
        };
        e.events().publish((symbol_short!("ADD"), symbol_short!("admin")), event);

        true
    }

    pub fn get_admin_list(e: Env) -> Vec<Address> {
        e.storage().persistent().get(&Datakey::AdminList).unwrap_or_else(|| Vec::new(&e))
    }
    
    pub fn is_admin(e: Env, address: Address) -> bool {
        let admin_list = RosterContract::get_admin_list(e);
        admin_list.contains(address)
    }
    
    pub fn remove_admin(e: Env, caller: Address, admin_to_remove: Address) -> bool {
        // Only an admin who signed this call may remove other admins
        Self::require_admin_auth(e.clone(), caller);
        Self::remove_admin_unchecked(e, admin_to_remove)
    }

    /// Removes an admin. The caller must already have been authenticated.
    fn remove_admin_unchecked(e: Env, admin_to_remove: Address) -> bool {
        
        let admin_list: Vec<Address> = e.storage().persistent().get(&Datakey::AdminList).unwrap();
        
        // Check if the admin to remove is the initial admin
        if admin_list.get(0).unwrap().clone() == admin_to_remove {
            panic!("cannot remove initial admin");
        }
        
        // Create a new admin list without the admin to remove
        let mut new_admin_list = Vec::new(&e);
        let mut admin_found = false;
        
        for admin in admin_list.iter() {
            if admin.clone() == admin_to_remove {
                admin_found = true;
            } else {
                new_admin_list.push_back(admin.clone());
            }
        }
        
        if !admin_found {
            panic!("admin not found");
        }
        
        pset(&e, &Datakey::AdminList, &new_admin_list);
        
        // Emit admin removed event
        e.events().publish((symbol_short!("REMOVE"), symbol_short!("admin")), AdminEvent {
            admin: admin_to_remove.clone(),
        });
        
        true
    }

    /// Anyone may call this to keep the contract alive: extends the lifetime
    /// of the contract instance, its configuration and its admin list.
    pub fn extend_ttl(e: Env) {
        touch(&e);
    }

    /// Anyone may call this to extend the lifetime of a member's record.
    pub fn extend_member_ttl(e: Env, member: Address) {
        bump(&e, &Datakey::Member(member));
    }

    fn require_admin_auth(e: Env, caller: Address) {
        touch(&e);
        if !Self::is_admin(e.clone(), caller.clone()) {
            panic!("unauthorized: admin access required");
        }
        caller.require_auth();
    }

}


// ── Storage lifetime (L-3) ──────────────────────────────────────────────────
//
// Persistent entries and the contract instance are archived when their TTL
// runs out, and a call that needs an archived entry fails until someone pays
// to restore it. Every write extends what it writes, every state-changing
// call extends the instance and the entries all calls depend on, and the
// extend_* functions let anyone (a keeper) do the same for entries that are
// only ever read.

pub const DAY_IN_LEDGERS: u32 = 17_280;
/// Lifetime an entry is extended to.
pub const TTL_BUMP: u32 = 90 * DAY_IN_LEDGERS;
/// An entry is extended only once its remaining lifetime is below this.
pub const TTL_THRESHOLD: u32 = 60 * DAY_IN_LEDGERS;

fn bump<K: IntoVal<Env, Val>>(e: &Env, key: &K) {
    if e.storage().persistent().has(key) {
        e.storage().persistent().extend_ttl(key, TTL_THRESHOLD, TTL_BUMP);
    }
}

/// Persistent set that also extends the entry's lifetime.
fn pset<K: IntoVal<Env, Val>, V: IntoVal<Env, Val>>(e: &Env, key: &K, value: &V) {
    e.storage().persistent().set(key, value);
    e.storage().persistent().extend_ttl(key, TTL_THRESHOLD, TTL_BUMP);
}

/// Extend the instance and the entries every call depends on.
fn touch(e: &Env) {
    e.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_BUMP);
    bump(e, &Datakey::Roster);
    bump(e, &Datakey::AdminList);
    bump(e, &Datakey::Admin);
}

/// Validates that an amount is non-negative and within u32 range
/// 
/// # Arguments
/// * `amount` - The amount to validate
/// 
/// # Returns
/// * `bool` - True if the amount is valid (non-negative and within u32 range)
fn validate_negative_amount(amount: i128) -> bool {
    // Check if amount is negative
    if amount < 0 {
        return false;
    }
    
    // Check if amount is within u32 range
    if amount > u32::MAX as i128 {
        return false;
    }
    
    true
}

fn storage_g<T: IntoVal<Env, Val> + TryFromVal<Env, Val>>(
    env: Env,
    kind: Kind,
    key: Datakey,
) -> Option<T> {
    let done: Option<T> = match kind {
        Kind::Instance => env.storage().instance().get(&key),

        Kind::Permanent => env.storage().persistent().get(&key),

        Kind::Temporary => env.storage().temporary().get(&key),
    };

    done
}

fn storage_p<T: IntoVal<Env, Val>>(env: Env, value: T, kind: Kind, key: Datakey) -> bool {
    let done: bool = match kind {
        Kind::Instance => {
            env.storage().instance().set(&key, &value);
            true
        }

        Kind::Permanent => {
            pset(&env, &key, &value);
            true
        }

        Kind::Temporary => {
            env.storage().temporary().set(&key, &value);
            true
        }
    };

    done
}



mod test;
mod rent_tests;
