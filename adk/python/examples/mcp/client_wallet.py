"""Call an MCP server with a wallet-signed request and LangChain tools.

Run from the repository root:
    python examples/mcp/server.py       # terminal 1
    OPENAI_API_KEY=... python examples/mcp/client_wallet.py  # terminal 2

Set WEIL_WALLET_FILE if the wallet export is not ./wallet.wc. The server's
``weil_middleware()`` checks the signature before allowing its secured tools.
"""

import asyncio
import os
from pathlib import Path

from langchain.agents import create_agent
from langchain_mcp_adapters.tools import load_mcp_tools
from langchain_openai import ChatOpenAI
from mcp.client.session import ClientSession
from mcp.client.streamable_http import streamablehttp_client
from weil_wallet import Wallet

from weil_ai.auth import build_auth_headers

# Change this URL to connect to another Streamable HTTP MCP server.
MCP_SERVER_URL = "http://localhost:8001/mcp"


async def run(query: str) -> None:
    # This example signs locally with the wallet export. Use an identity-backed
    # signer instead when the caller's key is held by Sentinel.
    wallet = Wallet.from_account_export_file(
        Path(os.environ.get("WEIL_WALLET_FILE", "wallet.wc"))
    )
    headers = build_auth_headers(wallet)

    async with streamablehttp_client(MCP_SERVER_URL, headers=headers) as (
        read,
        write,
        _,
    ):
        async with ClientSession(read, write) as session:
            await session.initialize()

            # The agent can only call tools exposed by this MCP server. Add or
            # remove server tools to change what this client can ask it to do.
            tools = await load_mcp_tools(session)
            llm = ChatOpenAI(
                # Set OPENAI_MODEL to try another model supported by your account.
                model=os.environ.get("OPENAI_MODEL", "gpt-4o-mini"),
                temperature=0,
                api_key=os.environ["OPENAI_API_KEY"],
            )
            agent = create_agent(
                model=llm,
                tools=tools,
                # Change this instruction to guide how the agent uses the MCP tools.
                system_prompt="Answer using the tools available from the MCP server.",
            )

            # Change the query passed to run() below to try another server task.
            response = await agent.ainvoke(
                {"messages": [{"role": "user", "content": query}]}
            )
            print(response["messages"][-1].content)


if __name__ == "__main__":
    asyncio.run(run("Search about Techox!"))
