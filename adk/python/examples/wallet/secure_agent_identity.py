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
from hashlib import sha256


from coincurve import PrivateKey, ecdsa

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import weil_ai


class MyAgent:
    def run(self, query: str) -> str:
        return f"handled: {query}"


# Example implementation: it reads the agent's secret key from an environment
# variable. Provide your own to match wherever you keep that key (an env var,
# a KMS, Vault, ...); it just has to return the signature for ``message``.
def get_signature(message: bytes) -> str:
    """Sign an agent authentication challenge."""
    auth_key_hex = os.environ["WEIL_AGENT_SECRET_KEY"]
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()


@weil_ai.agent(
    identity=os.environ["WEIL_IDENTITY"],
    auth_signer=get_signature,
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
