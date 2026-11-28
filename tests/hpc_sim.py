"""Run a local two-node HPC fixture or its SSH regression suite."""

import argparse
import sys

from hpc_sim.cluster import Cluster, FAULTS, STATE_ROOT
from hpc_sim.scenarios import run


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("up", "status", "down", "test"):
        commands.add_parser(action)
    commands.add_parser("fault").add_argument("name", choices=FAULTS)
    args = parser.parse_args()
    cluster = Cluster(STATE_ROOT / "manual")
    if args.action == "up":
        cluster.up()
        cluster.print_connection_info()
    elif args.action == "status":
        cluster.status()
    elif args.action == "fault":
        cluster.fault(args.name)
    elif args.action == "down":
        cluster.down()
    else:
        run()


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        sys.exit(str(error))
