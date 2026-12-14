"""LangChain agent that calls mcp_server.py using a Weil agent identity.

The @weil_ai.agent(identity=...) decorator resolves the wallet from the
Agent Registry and exposes agent.get_auth_headers() — signed
X-Wallet-Address / X-Signature / X-Message / X-Timestamp headers that the
server's weil_middleware() verifies before @secured runs.

Usage:
    export OPENAI_API_KEY=...
    export WEIL_IDENTITY=... WEIL_AGENT_SECRET_KEY=...
    export WEIL_IDENTITY_2=... WEIL_AGENT_SECRET_KEY_2=...
    python examples/mcp/server.py             # in one terminal
    python examples/mcp/client_identity.py      # in another
"""

from functools import partial
import asyncio
import os
from hashlib import sha256


from coincurve import PrivateKey, ecdsa
import weil_ai
from langchain_mcp_adapters.tools import load_mcp_tools
from langchain_openai import ChatOpenAI
from langgraph.prebuilt import create_react_agent
from mcp.client.session import ClientSession
from mcp.client.streamable_http import streamablehttp_client


def sign_challenge(identity: str, message: bytes) -> str:
    """Sign an auth challenge using the key configured for this identity."""
    auth_key_hex = os.environ[SIGNING_KEYS[identity]]
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()


MCP_SERVER_URL = "http://localhost:8001/mcp"
IDENTITY = os.environ["WEIL_IDENTITY"]
IDENTITY_2 = os.environ["WEIL_IDENTITY_2"]
SIGNING_KEYS = {
    IDENTITY: "WEIL_AGENT_SECRET_KEY",
    IDENTITY_2: "WEIL_AGENT_SECRET_KEY_2",
}


# step 0
class MyAgent:
    def __init__(self):
        self.llm = ChatOpenAI(
            model="gpt-4o-mini",
            temperature=0,
            api_key=os.environ["OPENAI_API_KEY"],
        )


    async def run_with_tools(self, tools, query: str) -> str:
        runner = create_react_agent(self.llm, tools)
        resp = await runner.ainvoke(
            {"messages": [{"role": "user", "content": query}]}
        )
        return resp["messages"][-1].content


# step 1
get_signature = partial(sign_challenge, IDENTITY)

@weil_ai.agent(
    identity=IDENTITY,
    auth_signer=get_signature,
    verify=True,
)
def create_agent():
    return MyAgent()

get_second_signature = partial(sign_challenge, IDENTITY_2)

@weil_ai.agent(
    identity=IDENTITY_2,
    auth_signer=get_second_signature,
    verify=True,
)
def create_agent2():
    return MyAgent()


async def main() -> None:
    agent = create_agent()

    agent2 = create_agent2()

    # Sign the four X-* headers with the identity-resolved wallet.
    headers = await agent.aget_auth_headers()

    async with streamablehttp_client(MCP_SERVER_URL, headers=headers) as (r, w, _):
        async with ClientSession(r, w) as session:
            await session.initialize()
            tools = await load_mcp_tools(session)
            # websearch, imfs,....
            print(await agent.run_with_tools(tools, "Search about Weilliptic"))


if __name__ == "__main__":
    asyncio.run(main())
