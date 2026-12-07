#!/usr/bin/env python3
"""Resolve an Agent Registry wallet through native HTTPS and secure memory.

Required environment:
    WEIL_IDENTITY
    WEIL_AGENT_SECRET_KEY

Optional environment:
    SENTINEL_HOST          Defaults to the production Sentinel endpoint.

"""

from __future__ import annotations

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import weil_ai


class MyAgent:
    def run(self, query: str) -> str:
        return f"handled: {query}"


@weil_ai.agent(
    identity=os.environ["WEIL_IDENTITY"],
    secret_key=os.environ["WEIL_AGENT_SECRET_KEY"],
    # Point this at a compatible Sentinel endpoint for a non-default environment.
    sentinel_host=os.environ.get("SENTINEL_HOST", "https://sentinel.weilliptic.ai"),
    # These options keep wallet key material in protected native memory.
    secure=True,
    # Require memory locking and process hardening instead of silently skipping them.
    require_lock=True,
    harden_process=True,
)
def create_agent() -> MyAgent:
    return MyAgent()


if __name__ == "__main__":
    agent = create_agent()
    try:
        print("secure memory:", agent.weil_wallet.security_status())
        print("organization:", agent.weil_wallet.org)
        print(agent.run("hello"))
    finally:
        agent.weil_wallet.close()
