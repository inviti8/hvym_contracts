#![no_std]

use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short, Address, Env, IntoVal, 
    TryFromVal, Val, Vec, Error, Symbol, String, BytesN, FromVal, Bytes, token,
    token::StellarAssetClient
};

// Event types
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinEvent {
    pub member: Address,
    pub amount: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoveEvent {
    pub member: Address,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishFileEvent {
    /// The account that signed the call. This is who published.
    pub caller: Address,
    /// Supplied by the caller and not checked: nodes put their encryption
    /// public key here. Trust it only as "what this caller says its key is".
    pub publisher: String,
    pub ipfs_hash: String,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishEncryptedEvent {
    /// The account that signed the call. This is who published.
    pub caller: Address,
    /// Supplied by the caller and not checked: nodes put their encryption
    /// public key here. Trust it only as "what this caller says its key is".
    pub publisher: String,
    pub recipient: String,
    pub ipfs_hash: String,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminEvent {
    pub admin: Address,
}

const ID: Symbol = symbol_short!("COLLECTIV");
const ADMIN: Symbol = symbol_short!("admin");
const HEAVYMETA: Symbol = symbol_short!("HVYM");
const OPUS: Symbol = symbol_short!("OPUS");
/// Instance flag: OPUS mint authority has been handed to another address
/// (set_opus_admin), so this contract can no longer mint rewards.
const OPUS_MOVED: Symbol = symbol_short!("OPUSMOVED");

// =============================================================================
// WASM IMPORTS (standardized location for both local and cloud builds)
// =============================================================================
// These imports use the standardized wasm/ directory in the project root

// Define the WASM files as constants
const PINTHEON_NODE_TOKEN_WASM: &[u8] = 
    include_bytes!("../../wasm/pintheon_node_token.optimized.wasm");

const PINTHEON_IPFS_TOKEN_WASM: &[u8] = 
    include_bytes!("../../wasm/pintheon_ipfs_token.optimized.wasm");

// Note: opus_token is deployed separately and set via set_opus_token method

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Datakey {
    Member(Address),
    Collective,
    Admin,
    AdminList,
    /// (publisher account, ipfs hash): that this member published this hash
    Published(Address, String),
    /// When this member was last paid the OPUS reward (ledger timestamp)
    LastReward(Address),
}

/// A member earns the OPUS reward for deploy_ipfs_token at most once in
/// this many seconds. Further tokens in the period deploy as usual and earn
/// nothing.
pub const REWARD_PERIOD_SECS: u64 = 24 * 60 * 60;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Member {
    pub address: Address,
    pub paid: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Collective {
   pub symbol: Symbol,
   pub join_fee: u32,
   pub mint_fee: u32,
   pub pay_token: Address,
   pub opus_reward: u32,
   /// Percentage of Opus reward that goes to collective treasury (0-30)
   /// Default: 10 (meaning 10% to collective, 90% to publisher)
   pub opus_split: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Kind {
    Instance,
    Permanent,
    Temporary,
}

#[contract]
pub struct CollectiveContract;

#[contractimpl]
impl CollectiveContract {
    
    /// Constructor for the Collective contract
    ///
    /// # Arguments
    /// * `admin` - The admin address
    /// * `join_fee` - Fee to join the collective (in stroops)
    /// * `mint_fee` - Fee to publish a file (in stroops)
    /// * `token` - The payment token address (e.g., XLM)
    /// * `reward` - Opus reward per file (in Opus tokens)
    /// * `split` - Percentage of Opus reward to collective treasury (0-30, default 10)
    pub fn __constructor(e: Env, admin: Address, join_fee: u32, mint_fee: u32, token: Address, reward: u32, split: u32) {
        // Validate split is within allowed range (0-30%)
        if split > 30 {
            panic!("opus_split must be between 0 and 30");
        }

        e.storage().instance().set(&ADMIN, &admin);

        let collective = Collective {
            symbol: HEAVYMETA,
            join_fee,
            mint_fee,
            pay_token: token,
            opus_reward: reward,
            opus_split: split,
        };

        // Initialize admin list with the initial admin
        let mut admin_list = Vec::new(&e);
        admin_list.push_back(admin.clone());

        pset(&e, &Datakey::Admin, &admin);
        pset(&e, &Datakey::AdminList, &admin_list);
        pset(&e, &Datakey::Collective, &collective);
    }

    pub fn fund_contract(e: Env, caller: Address, fund_amount: u32) -> i128 {
        touch(&e);

        caller.require_auth();

        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        let client = token::Client::new(&e, &collective.pay_token);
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

    pub fn join(e: Env, caller: Address) {
        touch(&e);

        if e.storage().persistent().has(&Datakey::Member(caller.clone())) {
            panic!("already part of collective");
        }

        caller.require_auth();
        let collective: Collective = e.storage().persistent().get(&Datakey::Collective).unwrap();
        let client = token::Client::new(&e, &collective.pay_token);
        let balance = client.balance(&caller);
        let join_fee = collective.join_fee as i128;

        if balance < join_fee {
            panic!("not enough to cover fee");
        }

        client.transfer(&caller, &e.current_contract_address(), &join_fee);
        pset(&e, &Datakey::Member(caller.clone()), &collective.join_fee);

        // Publish join event
        let event = JoinEvent {
            member: caller.clone(),
            amount: collective.join_fee,
        };
        e.events().publish((symbol_short!("JOIN"), symbol_short!("member")), event);
    }

    pub fn withdraw(e:Env, caller: Address, recipient: Address)-> Result<bool, Error> {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        let client = token::Client::new(&e, &collective.pay_token);
        let join_fee = collective.join_fee as i128;
        let totalfees = client.balance(&e.current_contract_address());

        if totalfees < join_fee {
            panic!("not enough collected to withdraw");
        }

        client.transfer(&e.current_contract_address(), &recipient, &totalfees);

        Ok(true)
    }

    pub fn symbol(e: Env) -> Symbol {
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        collective.symbol
    }

    pub fn join_fee(e: Env) -> i128 {
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        collective.join_fee as i128
    }

    pub fn mint_fee(e: Env) -> i128 {
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        collective.mint_fee as i128
    }

    pub fn opus_reward(e: Env) -> i128 {
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        collective.opus_reward as i128
    }

    /// Returns the current Opus split percentage (0-30)
    /// This is the percentage of Opus rewards that go to the collective treasury
    pub fn opus_split(e: Env) -> u32 {
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        collective.opus_split
    }

    pub fn member_paid(e: Env, caller: Address) -> u32 {
        caller.require_auth();
        e.storage().persistent().get(&Datakey::Member(caller)).unwrap_or(0)
    }

    pub fn opus_address(e: Env)-> Address {
        let address: Address = e.storage().instance().get::<Symbol, Address>(&OPUS).expect("network not initialized");
        address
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
        let event = RemoveEvent {
            member: member_to_remove.clone(),
        };
        e.events().publish((symbol_short!("REMOVE"), symbol_short!("member")), event);
        
        true
    }

    pub fn deploy_node_token(e:Env, caller: Address, name: String, descriptor: String)-> Address{
        touch(&e);

        caller.require_auth();

        if !Self::is_member(e.clone(), caller.clone()) {
            panic!("unauthorized");
        }

        let ledger = e.ledger();
        let symbol = String::from_val(&e, &"HVYMNODE");
        let b: [u8; 32] = hash_string(&e, &name).into();
        let node_id = String::from_bytes(&e, &b);
        let established = ledger.timestamp();
        let wasm_hash = e.deployer().upload_contract_wasm(PINTHEON_NODE_TOKEN_WASM);
        let str_addr = Address::to_string(&caller);
        let salt = hash_string(&e, &str_addr);
        let constructor_args: Vec<Val> = (caller.clone(), name.clone(), symbol.clone(), node_id.clone(), descriptor.clone(), established.clone()).into_val(&e);

        let contract_id = Self::deploy_contract(e.clone(), caller.clone(), wasm_hash.clone(), salt.clone(), constructor_args.clone());
        
        // Mint tokens to the caller using StellarAssetClient
        let token_client = StellarAssetClient::new(&e, &contract_id);
        token_client.mint(&caller, &1);

        contract_id
    }

    pub fn deploy_ipfs_token(e:Env, caller: Address, name: String, ipfs_hash: String, file_type: String, gateways: String, _ipns_hash: Option<String>)-> Address{
        touch(&e);

        if Self::is_launched(e.clone()) == false {
            panic!("network not up");
        }

        caller.require_auth();

        if !Self::is_member(e.clone(), caller.clone()) {
            panic!("unauthorized");
        }

        // Junk strings must not earn a token and a reward
        if !is_plausible_cid(&ipfs_hash) {
            panic!("invalid ipfs hash");
        }
        
        let collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound not find collective");
        let client = token::Client::new(&e, &collective.pay_token);
        let balance = client.balance(&caller);
        let mint_fee = collective.mint_fee as i128;

        if balance < mint_fee {
            panic!("not enough to cover fee");
        }

        client.transfer(&caller, &e.current_contract_address(), &mint_fee);

        let ledger = e.ledger();
        let symbol = String::from_val(&e, &"HVYMFILE");
        let published = ledger.timestamp();
        let wasm_hash = e.deployer().upload_contract_wasm(PINTHEON_IPFS_TOKEN_WASM);
        // The token address depends on who deploys it as well as on the CID.
        // With the CID alone, the first member to see a public CID could take
        // the only collective-deployed token for it and lock its author out.
        let salt = ipfs_token_salt(&e, &caller, &ipfs_hash);
        let constructor_args: Vec<Val> = (caller.clone(), name.clone(), symbol.clone(), ipfs_hash.clone(), file_type.clone(), gateways.clone(), _ipns_hash.clone()).into_val(&e);

        let contract_id = Self::deploy_contract(e.clone(), caller.clone(), wasm_hash.clone(), salt.clone(), constructor_args.clone());

        // The reward is paid at most once per member per REWARD_PERIOD_SECS.
        // Paid on every call it could be farmed: each call costs mint_fee and
        // minted a full reward, with nothing limiting how often. The token is
        // deployed and its address returned either way.
        // No reward once mint authority has been handed over: this contract
        // can no longer mint, and trying would fail the whole deployment.
        if e.storage().instance().has(&OPUS_MOVED) {
            return contract_id;
        }
        let reward_key = Datakey::LastReward(caller.clone());
        let last_reward: Option<u64> = e.storage().persistent().get(&reward_key);
        if let Some(last) = last_reward {
            if published < last.saturating_add(REWARD_PERIOD_SECS) {
                return contract_id;
            }
        }
        pset(&e, &reward_key, &published);

        // Mint opus reward with split between publisher and collective treasury
        let opus_address: Address = e.storage().instance().get(&OPUS).unwrap();
        let opus_client = StellarAssetClient::new(&e, &opus_address);
        let total_reward = collective.opus_reward as i128;
        let split_percent = collective.opus_split as i128;

        // Calculate split: collective gets split_percent%, publisher gets the rest
        let collective_reward = (total_reward * split_percent) / 100;
        let publisher_reward = total_reward - collective_reward;

        // Mint publisher's share
        if publisher_reward > 0 {
            opus_client.mint(&caller, &publisher_reward);
        }

        // Mint collective's share to the contract treasury
        if collective_reward > 0 {
            opus_client.mint(&e.current_contract_address(), &collective_reward);
        }

        contract_id
    }

    /// Ledger timestamp from which `member`'s next deploy_ipfs_token earns
    /// the OPUS reward. 0 if it has never been paid one (so: now).
    pub fn next_reward_at(e: Env, member: Address) -> u64 {
        let last: Option<u64> = e.storage().persistent().get(&Datakey::LastReward(member));
        match last {
            Some(t) => t.saturating_add(REWARD_PERIOD_SECS),
            None => 0,
        }
    }

    /// Publish a file. Members only. `publisher` is free text supplied by
    /// the caller (nodes pass their encryption public key); the event also
    /// carries `caller`, the account that signed. Readers must key on
    /// `caller` and treat `publisher` only as that caller's claim.
    pub fn publish_file(e: Env, caller: Address, publisher: String, ipfs_hash: String) {
        touch(&e);
        caller.require_auth();
        Self::require_member_publisher(&e, &caller);

        // Recorded per (caller, hash): one member publishing a hash never
        // stops another member from publishing the same hash.
        let published_key = Datakey::Published(caller.clone(), ipfs_hash.clone());

        let collective: Collective = e.storage().persistent().get(&Datakey::Collective).unwrap();
        let client = token::Client::new(&e, &collective.pay_token);
        let balance = client.balance(&caller);
        let mint_fee = collective.mint_fee as i128;

        if balance < mint_fee {
            panic!("not enough to cover fee");
        }

        client.transfer(&caller, &e.current_contract_address(), &mint_fee);

        // Store the mapping from IPFS hash to publisher
        e.storage().temporary().set(&published_key, &true);
        
        // Publish file event
        let event = PublishFileEvent {
            caller: caller.clone(),
            publisher,
            ipfs_hash,
        };
        e.events().publish((symbol_short!("PUBLISH"), symbol_short!("file")), event);
    }

    /// Publish an encrypted share. Members only. `publisher` and
    /// `recipient` are not verified; the event also carries `caller`, the
    /// account that signed, and readers must key on that.
    pub fn publish_encrypted_share(e: Env, caller: Address, publisher: String, recipient: String, ipfs_hash: String) {
        touch(&e);
        caller.require_auth();
        Self::require_member_publisher(&e, &caller);
        let collective: Collective = e.storage().persistent().get(&Datakey::Collective).unwrap();
        let client = token::Client::new(&e, &collective.pay_token);
        let balance = client.balance(&caller);
        let mint_fee = collective.mint_fee as i128;

        if balance < mint_fee {
            panic!("not enough to cover fee");
        }

        client.transfer(&caller, &e.current_contract_address(), &mint_fee);

        // Publish encrypted share event
        let event = PublishEncryptedEvent {
            caller: caller.clone(),
            publisher,
            recipient,
            ipfs_hash,
        };
        e.events().publish((symbol_short!("PUBLISH"), symbol_short!("encrypted")), event);
    }

    /// Sets the OPUS token contract address and mints initial allocation to the caller.
    /// 
    /// # Important
    /// The collective contract must be set as the admin of the OPUS token contract
    /// before calling this function. This can be done by calling `set_admin` on the
    /// OPUS token contract with the collective contract's address.
    pub fn set_opus_token(e: Env, caller: Address, opus_contract_id: Address, initial_alloc: u32) -> bool {
        if CollectiveContract::is_launched(e.clone()) {
            panic!("opus already set");
        }

        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        
        // Get the OPUS token client
        let opus_client = token::StellarAssetClient::new(&e, &opus_contract_id);
        
        // Set the opus token contract ID
        e.storage().instance().set(&OPUS, &opus_contract_id);

        // Set this contract as the admin of the OPUS token
        // Note: This will only work if the caller is the current admin of the OPUS token
        // and has properly authorized this call
        opus_client.set_admin(&e.current_contract_address());
        
        // Mint initial allocation to the caller
        let allocation = initial_alloc as i128;
        opus_client.mint(&caller, &allocation);
        
        true
    }

    /// Admin: send the collective's own OPUS balance (its share of the
    /// rewards it has minted) to `recipient`. Returns the amount sent.
    pub fn withdraw_opus(e: Env, caller: Address, recipient: Address) -> i128 {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());

        let opus_address: Address = e.storage().instance().get(&OPUS).expect("network not initialized");
        let opus_client = token::Client::new(&e, &opus_address);
        let amount = opus_client.balance(&e.current_contract_address());
        if amount <= 0 {
            panic!("no opus to withdraw");
        }
        opus_client.transfer(&e.current_contract_address(), &recipient, &amount);
        amount
    }

    /// Initial admin only: hand OPUS mint authority to `new_admin` (a
    /// replacement collective, a multisig). This cannot be undone from here,
    /// and afterwards deploy_ipfs_token deploys tokens without a reward.
    pub fn set_opus_admin(e: Env, caller: Address, new_admin: Address) -> bool {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        let admin_list: Vec<Address> = e.storage().persistent().get(&Datakey::AdminList).unwrap();
        if admin_list.get(0).unwrap() != caller {
            panic!("unauthorized: initial admin only");
        }
        if new_admin == e.current_contract_address() {
            panic!("already the opus admin");
        }

        let opus_address: Address = e.storage().instance().get(&OPUS).expect("network not initialized");
        token::StellarAssetClient::new(&e, &opus_address).set_admin(&new_admin);
        e.storage().instance().set(&OPUS_MOVED, &true);

        let event = AdminEvent {
            admin: new_admin,
        };
        e.events().publish((symbol_short!("OPUS"), symbol_short!("admin")), event);

        true
    }

    /// False once set_opus_admin has moved mint authority away.
    pub fn is_opus_admin(e: Env) -> bool {
        Self::is_launched(e.clone()) && !e.storage().instance().has(&OPUS_MOVED)
    }

    pub fn is_launched(e: Env) -> bool {
        let launched = if e.storage().instance().get::<_, Address>(&OPUS).is_some() { true } else { false }; 

        launched
    }

    pub fn update_join_fee(e: Env, caller: Address, new_fee: u32) -> i128 {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        let  mut collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound find collective");
        collective.join_fee = new_fee;

        if !validate_negative_amount(new_fee as i128) {
            panic!("invalid amount, must be non-negative");
        }

        storage_p(e, collective, Kind::Permanent, Datakey::Collective);
        new_fee as i128
    }

    pub fn update_mint_fee(e: Env, caller: Address, new_fee: u32) -> i128 {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        let  mut collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound find collective");
        collective.mint_fee = new_fee;

        if !validate_negative_amount(new_fee as i128) {
            panic!("invalid amount, must be non-negative");
        }

        storage_p(e, collective, Kind::Permanent, Datakey::Collective);
        new_fee as i128
    }

    pub fn update_opus_reward(e: Env, caller: Address, new_reward: u32) -> i128 {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        let  mut collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("cound find collective");
        collective.opus_reward = new_reward;

        if !validate_negative_amount(new_reward as i128) {
            panic!("invalid amount, must be non-negative");
        }

        storage_p(e, collective, Kind::Permanent, Datakey::Collective);
        new_reward as i128
    }

    /// Updates the Opus split percentage (admin only)
    ///
    /// # Arguments
    /// * `new_split` - New split percentage (0-30)
    ///   - 0 = 100% to publisher, 0% to collective
    ///   - 10 = 90% to publisher, 10% to collective (default)
    ///   - 30 = 70% to publisher, 30% to collective (max)
    pub fn update_opus_split(e: Env, caller: Address, new_split: u32) -> u32 {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());

        // Validate split is within allowed range (0-30%)
        if new_split > 30 {
            panic!("opus_split must be between 0 and 30");
        }

        let mut collective: Collective = storage_g(e.clone(), Kind::Permanent, Datakey::Collective).expect("could not find collective");
        collective.opus_split = new_split;

        storage_p(e, collective, Kind::Permanent, Datakey::Collective);
        new_split
    }

    pub fn add_admin(e: Env, caller: Address, new_admin: Address) -> bool {
        CollectiveContract::require_admin_auth(e.clone(), caller.clone());
        
        let mut admin_list: Vec<Address> = e.storage().persistent().get(&Datakey::AdminList).unwrap();
        
        // Check if admin already exists
        for admin in admin_list.iter() {
            if admin == new_admin {
                panic!("admin already exists");
            }
        }
        
        admin_list.push_back(new_admin.clone());
        pset(&e, &Datakey::AdminList, &admin_list);

        // Publish add admin event
        let event = AdminEvent {
            admin: new_admin.clone(),
        };
        e.events().publish((symbol_short!("ADD"), symbol_short!("admin")), event);

        true
    }

    pub fn is_admin(e: Env, caller: Address) -> bool {
        let admin_list: Vec<Address> = e.storage().persistent().get(&Datakey::AdminList).unwrap();
        for admin in admin_list.iter() {
            if admin == caller {
                return true;
            }
        }
        false
    }

    pub fn get_admin_list(e: Env) -> Vec<Address> {
        e.storage().persistent().get(&Datakey::AdminList).unwrap()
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
        
        // Publish remove admin event
        let event = AdminEvent {
            admin: admin_to_remove.clone(),
        };
        e.events().publish((symbol_short!("REMOVE"), symbol_short!("admin")), event);
        
        true
    }

    /// Anyone may call this to keep the contract alive: extends the lifetime
    /// of the contract instance, its configuration and its admin list.
    pub fn extend_ttl(e: Env) {
        touch(&e);
    }

    /// Anyone may call this to extend the lifetime of a member's entries.
    pub fn extend_member_ttl(e: Env, member: Address) {
        bump(&e, &Datakey::Member(member.clone()));
        bump(&e, &Datakey::LastReward(member));
    }

    /// The caller (already authenticated) must be a member. The publisher
    /// string stays free text (nodes pass their encryption public key), so
    /// every publish event also carries the caller's address: readers bind
    /// the two, and nobody can publish under a key without being on record
    /// as the account that did it.
    fn require_member_publisher(e: &Env, caller: &Address) {
        if !Self::is_member(e.clone(), caller.clone()) {
            panic!("unauthorized: members only");
        }
        bump(e, &Datakey::Member(caller.clone()));
    }

    fn require_admin_auth(e: Env, caller: Address) {
        touch(&e);
        if !Self::is_admin(e.clone(), caller.clone()) {
            panic!("unauthorized: admin access required");
        }
        caller.require_auth();
    }

    fn deploy_contract(
        e: Env,
        caller: Address,
        wasm_hash: BytesN<32>,
        salt: BytesN<32>,
        constructor_args: Vec<Val>,
    ) -> Address {
        if !Self::is_member(e.clone(), caller.clone()) {
            panic!("unauthorized");
        }
        bump(&e, &Datakey::Member(caller.clone()));

        let deployed_address = e
            .deployer()
            .with_address(e.current_contract_address(), salt)
            .deploy_v2(wasm_hash, constructor_args);

        deployed_address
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
    bump(e, &Datakey::Collective);
    bump(e, &Datakey::AdminList);
    bump(e, &Datakey::Admin);
}

fn hash_string(env: &Env, s: &String) -> BytesN<32> {
    let len = s.len() as usize;
    let mut bytes = [0u8; 100];
    let bytes = &mut bytes[0..len];
    s.copy_into_slice(bytes);
    let mut b = Bytes::new(env);
    b.copy_from_slice(0, bytes);
    env.crypto().sha256(&b).to_bytes()
}

/// Longest ipfs_hash accepted (and the size of hash_string's buffer).
const MAX_CID_LEN: usize = 100;

/// Salt for a file token: sha256(caller address string || ipfs_hash). The
/// address string has a fixed length, so the two parts cannot run together.
fn ipfs_token_salt(env: &Env, caller: &Address, ipfs_hash: &String) -> BytesN<32> {
    let addr = Address::to_string(caller);
    let addr_len = addr.len() as usize;
    let hash_len = ipfs_hash.len() as usize;
    let mut buf = [0u8; 100 + MAX_CID_LEN];
    addr.copy_into_slice(&mut buf[..addr_len]);
    ipfs_hash.copy_into_slice(&mut buf[addr_len..addr_len + hash_len]);
    let mut b = Bytes::new(env);
    b.copy_from_slice(0, &buf[..addr_len + hash_len]);
    env.crypto().sha256(&b).to_bytes()
}

/// Shape check only, not a full CID parse: a CIDv0 ("Qm" + 44 base58
/// characters, 46 in all) or a base32 CIDv1 ("b" prefix, at least the 59
/// characters of a sha2-256 CID), ASCII letters and digits only.
fn is_plausible_cid(s: &String) -> bool {
    let len = s.len() as usize;
    if len < 46 || len > MAX_CID_LEN {
        return false;
    }
    let mut buf = [0u8; MAX_CID_LEN];
    let bytes = &mut buf[..len];
    s.copy_into_slice(bytes);
    if !bytes.iter().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    if bytes[0] == b'Q' && bytes[1] == b'm' {
        len == 46
    } else if bytes[0] == b'b' {
        len >= 59
    } else {
        false
    }
}

fn validate_negative_amount(amount: i128)-> bool {
    let amt: u32 = amount as u32;
    amt ==0 || (amt & 0xffffffff) > 0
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
mod publish_tests;
