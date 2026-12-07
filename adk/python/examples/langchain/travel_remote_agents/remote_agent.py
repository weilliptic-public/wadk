#!/usr/bin/env python3
"""Remote LangChain hotel agent, served over signed HTTP.

Run (from this folder), either:
    python remote_agent.py
    uvicorn remote_agent:app --port 8124

See root_agent.py for the caller.
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

import uvicorn

import weil_ai
import weil_ai.langchain as weil_langchain
from langchain_core.tools import tool
from langchain_openai import ChatOpenAI

MODEL = "gpt-5.1"
API_KEY = os.environ.get("OPENAI_API_KEY", "")
REMOTE_IDENTITY = os.environ["WEIL_REMOTE_IDENTITY"]
VERIFY_SENTINEL_TLS = True

HOST, PORT = "127.0.0.1", 8124


@tool
def lookup_hotels(city: str) -> str:
    """Look up hotels in a city."""
    return f"Hotels in {city}: Grand Hotel (4.6, Rs 5500), Hotel Central (4.3, Rs 3800)."


class HotelAgent:
    """The remote agent: a LangChain agent behind a string-in/string-out run()."""

    def __init__(self) -> None:
        self.agent = weil_langchain.create_agent(
            model=ChatOpenAI(model=MODEL, temperature=0, api_key=API_KEY),
            tools=[lookup_hotels],
            name="hotel_agent",
            system_prompt=(
                "You are a hotel specialist. Use lookup_hotels and return a "
                "short answer."
            ),
        )

    async def run(self, text: str) -> str:
        out = await self.agent.ainvoke(
            {"messages": [{"role": "user", "content": text}]}
        )
        return out["messages"][-1].content


@weil_ai.agent(identity=REMOTE_IDENTITY, secret_key=os.environ["WEIL_REMOTE_SECRET_KEY"], verify=VERIFY_SENTINEL_TLS)
def build_hotel_agent() -> HotelAgent:
    return HotelAgent()


hotel_agent = build_hotel_agent()
app = hotel_agent.to_secure_http()


if __name__ == "__main__":
    uvicorn.run(app, host=HOST, port=PORT, log_level="info")
