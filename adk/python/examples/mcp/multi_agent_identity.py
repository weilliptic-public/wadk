"""Multiple identity agents calling a secured MCP tool.

Run ``examples/mcp/server.py`` separately, then provide identities for agents
that should both pass and fail ``@secured("engg.acme")``.
"""

from __future__ import annotations

import asyncio
import os

import weil_ai
from langchain_mcp_adapters.tools import load_mcp_tools
from mcp.client.session import ClientSession
from mcp.client.streamable_http import streamablehttp_client

MCP_SERVER_URL = os.environ.get("MCP_SERVER_URL", "http://localhost:8001/mcp")


class ToolAgent:
    async def run_with_tools(self, tools, query: str) -> str:
        tool = next(t for t in tools if t.name == "search")
        return await tool.ainvoke({"query": query})


def create_agent(identity: str, secret_key: str):
    @weil_ai.agent(identity=identity, secret_key=secret_key, verify=True)
    def factory():
        return ToolAgent()

    return factory()


async def call_secured_tool(label: str, agent) -> None:
    headers = agent.get_auth_headers()
    async with streamablehttp_client(MCP_SERVER_URL, headers=headers) as (r, w, _):
        async with ClientSession(r, w) as session:
            await session.initialize()
            tools = await load_mcp_tools(session)
            result = await agent.run_with_tools(tools, "Search about Weilliptic")
            print(f"{label}: {result}")


async def main() -> None:
    identities = {
        "allowed": (os.environ["WEIL_IDENTITY_ALLOWED"], os.environ["WEIL_SECRET_KEY_ALLOWED"]),
        "denied": (os.environ["WEIL_IDENTITY_DENIED"], os.environ["WEIL_SECRET_KEY_DENIED"]),
    }
    agents = {
        label: create_agent(identity, secret_key)
        for label, (identity, secret_key) in identities.items()
    }
    await asyncio.gather(
        *(call_secured_tool(label, agent) for label, agent in agents.items())
    )


if __name__ == "__main__":
    asyncio.run(main())
