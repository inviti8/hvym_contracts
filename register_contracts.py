#!/usr/bin/env python3
"""
Record the deployed contract IDs in the on-chain hvym_registry, which is
where the portal, the nodes and the tunnel server look them up.

Reads deployments.{network}.json (written by deploy_contracts.py). For each
deployed contract it calls set_contract_id; for each --skip name it removes
any entry the registry still has, so clients cannot find a contract that
was left out of the launch. The caller must be an admin of the registry.

    python register_contracts.py --deployer-acct lepus-luminary-1 --network public \
        --skip hvym_pin_service --skip hvym_pin_service_factory --dry-run

Drop --dry-run to send. Check the result with verify_registry.py.
"""

import argparse
import subprocess
import sys

import deploy_contracts as dc

REGISTRY = "hvym_registry"


def invoke(registry_id, source, call, send=True):
    cmd = [
        "stellar", "contract", "invoke",
        "--id", registry_id,
        "--source", source,
        "--rpc-url", dc.RPC_URL,
        "--network-passphrase", dc.NETWORK_PASSPHRASE,
    ]
    if not send:
        cmd.append("--send=no")
    cmd += ["--"] + call
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip())
    return result.stdout.strip()


def registry_id_from_file(deployments, args):
    return args.registry_id or deployments.get(REGISTRY, {}).get("contract_id")


def main():
    parser = argparse.ArgumentParser(description="Record deployed contract IDs in hvym_registry")
    parser.add_argument("--deployer-acct", required=True, help="Stellar CLI identity that is a registry admin")
    parser.add_argument("--network", default=None, help="testnet or public (default: STELLAR_NETWORK, else public)")
    parser.add_argument("--registry-id", default=None, help="Registry contract ID (default: hvym_registry in the deployments file)")
    parser.add_argument("--skip", action="append", default=[], metavar="CONTRACT",
                        help="Contract left out of the launch: not registered, and removed if registered (repeatable)")
    parser.add_argument("--testnet-entries", action="store_true",
                        help="With --network public: record the TESTNET contract IDs (from deployments.testnet.json) "
                             "in the mainnet registry, which holds both networks' entries")
    parser.add_argument("--dry-run", action="store_true", help="Print what would be sent; send nothing")
    args = parser.parse_args()

    dc.resolve_network(args.network)
    deployments = dc.load_deployments()
    kind = "Testnet" if dc.NETWORK == "testnet" else "Mainnet"
    if args.testnet_entries:
        if dc.NETWORK != "public":
            parser.error("--testnet-entries goes with --network public")
        if not registry_id_from_file(deployments, args):
            sys.exit("No registry ID")
        import json
        registry_holder = deployments
        with open(dc.PROJECT_ROOT / "deployments.testnet.json") as f:
            deployments = json.load(f)
        deployments[REGISTRY] = registry_holder.get(REGISTRY, {})
        kind = "Testnet"
    # the CLI takes an enum argument as JSON: "Mainnet" with its quotes
    kind_arg = '"' + kind + '"'
    registry_id = args.registry_id or deployments.get(REGISTRY, {}).get("contract_id")
    if not registry_id:
        sys.exit(f"No {REGISTRY} contract_id in {dc.get_deployments_file()}; pass --registry-id")
    unknown = [name for name in args.skip if name not in dc.CONTRACTS]
    if unknown:
        parser.error(f"--skip: not a contract: {', '.join(unknown)}")

    todo = []
    for name in dc.CONTRACTS:
        entry = deployments.get(name)
        contract_id = entry.get("contract_id") if isinstance(entry, dict) else None
        if name == REGISTRY or name in args.skip or not contract_id:
            continue          # upload-only contracts have no ID to record
        todo.append((name, contract_id))

    print(f"Registry {registry_id} ({kind}), as {args.deployer_acct}")
    for name, contract_id in todo:
        print(f"  set     {name:28} {contract_id}")
    for name in args.skip:
        print(f"  remove  {name:28} (if registered)")
    if args.dry_run:
        print("Dry run: nothing sent.")
        return

    caller = subprocess.run(["stellar", "keys", "public-key", args.deployer_acct],
                            capture_output=True, text=True, check=True).stdout.strip().splitlines()[-1]
    failed = []
    for name, contract_id in todo:
        try:
            invoke(registry_id, args.deployer_acct, [
                "set_contract_id", "--caller", caller, "--name", name,
                "--network", kind_arg, "--contract_id", contract_id])
            print(f"set {name}")
        except RuntimeError as e:
            failed.append(name)
            print(f"FAILED set {name}: {e}")
    for name in args.skip:
        try:
            has = invoke(registry_id, args.deployer_acct, [
                "has_contract_id", "--name", name, "--network", kind_arg], send=False)
            if has.strip() != "true":
                print(f"{name} is not registered")
                continue
            invoke(registry_id, args.deployer_acct, [
                "remove_contract_id", "--caller", caller, "--name", name, "--network", kind_arg])
            print(f"removed {name}")
        except RuntimeError as e:
            failed.append(name)
            print(f"FAILED remove {name}: {e}")
    if failed:
        sys.exit(f"Not done: {', '.join(failed)}")
    print("Registry updated. Check it: python verify_registry.py --network " + dc.NETWORK)


if __name__ == "__main__":
    main()
