"""Multiple identity agents calling a secured MCP tool.

Run ``examples/mcp/server.py`` separately, then provide identities for agents
that should both pass and fail ``@secured("engg.weil")``.
"""

from __future__ import annotations

from functools import partial
import asyncio
import os
from hashlib import sha256
from typing import Callable


from coincurve import PrivateKey, ecdsa
import weil_ai
from langchain_mcp_adapters.tools import load_mcp_tools
from mcp.client.session import ClientSession
from mcp.client.streamable_http import streamablehttp_client


def sign_challenge(identity: str, signing_keys: dict, message: bytes) -> str:
    """Sign a message using the secret key for this agent identity."""
    key_var = signing_keys[identity]                # e.g. "WEIL_SECRET_KEY_ALLOWED"
    key_hex = os.environ[key_var]                   # the actual secret key (hex)
    auth_key = PrivateKey(bytes.fromhex(key_hex))
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()


MCP_SERVER_URL = os.environ.get("MCP_SERVER_URL", "http://localhost:8001/mcp")


class ToolAgent:
    async def run_with_tools(self, tools, query: str) -> str:
        tool = next(t for t in tools if t.name == "search")
        return await tool.ainvoke({"query": query})


def create_agent(identity: str, auth_signer: Callable[[bytes], str]):
    """Create one agent that signs with its own identity's key."""
    @weil_ai.agent(identity=identity, auth_signer=auth_signer, verify=True)
    def factory():
        return ToolAgent()

    return factory()


async def call_secured_tool(label: str, agent) -> None:
    headers = await agent.aget_auth_headers()
    async with streamablehttp_client(MCP_SERVER_URL, headers=headers) as (r, w, _):
        async with ClientSession(r, w) as session:
            await session.initialize()
            tools = await load_mcp_tools(session)
            result = await agent.run_with_tools(tools, "Search about Weilliptic")
            print(f"{label}: {result}")


async def main() -> None:
    identities = {
        "allowed": os.environ["WEIL_IDENTITY_ALLOWED"],
        "denied": os.environ["WEIL_IDENTITY_DENIED"],
    }
    # identity -> name of the env var holding its secret key
    signing_keys = {
        identity: f"WEIL_SECRET_KEY_{label.upper()}"
        for label, identity in identities.items()
    }

    agents = {}
    for label, identity in identities.items():
        # partial fixes the identity + key map; the SDK later calls
        # get_signature(message) with just the bytes it needs signed.
        get_signature = partial(sign_challenge, identity, signing_keys)
        agents[label] = create_agent(identity, get_signature)
    await asyncio.gather(
        *(call_secured_tool(label, agent) for label, agent in agents.items())
    )


if __name__ == "__main__":
    asyncio.run(main())
