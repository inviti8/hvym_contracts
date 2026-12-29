#!/usr/bin/env python3
"""
Keep the deployed contracts' storage alive.

Soroban archives storage that nobody pays to keep. Each contract here has an
extend_ttl function anyone may call: once an entry has less than 60 days
left it is extended to 90. So run this at least every 60 days; monthly is a
comfortable schedule. Any funded identity will do, it needs no admin rights.

    python extend_ttl.py --source mainnet-deployer --network public
    python extend_ttl.py --source mainnet-deployer --network public --member G... --member G...

--member also extends that member's own records in the roster and the
collective (members' records are separate entries; using the contracts
extends them as well, so this matters only for members who have been idle).
Token contracts (opus_token, file and node tokens) have no such function.
"""

import argparse
import subprocess
import sys

import deploy_contracts as dc

# contract -> its per-member function, if it has one
EXTENDABLE = {
    "hvym_registry": None,
    "hvym_roster": "extend_member_ttl",
    "hvym_collective": "extend_member_ttl",
    "hvym_cert_registry": None,
    "hvym_pin_service": None,
    "hvym_pin_service_factory": None,
}


def invoke(contract_id, source, call):
    cmd = [
        "stellar", "contract", "invoke",
        "--id", contract_id,
        "--source", source,
        "--rpc-url", dc.RPC_URL,
        "--network-passphrase", dc.NETWORK_PASSPHRASE,
        "--",
    ] + call
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip())


def main():
    parser = argparse.ArgumentParser(description="Extend the storage lifetime of the deployed contracts")
    parser.add_argument("--source", required=True, help="Stellar CLI identity that pays the fees (any funded account)")
    parser.add_argument("--network", default=None, help="testnet or public (default: STELLAR_NETWORK, else public)")
    parser.add_argument("--member", action="append", default=[], metavar="ADDRESS",
                        help="Also extend this member's roster and collective records (repeatable)")
    parser.add_argument("--skip", action="append", default=[], metavar="CONTRACT",
                        help="Leave a contract out, e.g. one not deployed for this launch (repeatable)")
    parser.add_argument("--dry-run", action="store_true", help="Print what would be sent; send nothing")
    args = parser.parse_args()

    dc.resolve_network(args.network)
    deployments = dc.load_deployments()
    calls = []
    for name, member_fn in EXTENDABLE.items():
        entry = deployments.get(name)
        contract_id = entry.get("contract_id") if isinstance(entry, dict) else None
        if not contract_id or name in args.skip:
            continue
        calls.append((name, contract_id, ["extend_ttl"]))
        if member_fn:
            for member in args.member:
                calls.append((name, contract_id, [member_fn, "--member", member]))

    if not calls:
        sys.exit(f"No deployed contracts in {dc.get_deployments_file()}")
    failed = 0
    for name, contract_id, call in calls:
        label = f"{name} {' '.join(call)}"
        if args.dry_run:
            print(f"would call {contract_id} {label}")
            continue
        try:
            invoke(contract_id, args.source, call)
            print(f"ok      {label}")
        except RuntimeError as e:
            failed += 1
            print(f"FAILED  {label}: {e}")
    if failed:
        sys.exit(f"{failed} call(s) failed")


if __name__ == "__main__":
    main()
